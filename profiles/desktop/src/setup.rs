//! Hardware-blind First-Boot Device Owner Setup state machine ([`FirstBootGate`]),
//! rendered strictly once when persistent storage is still unformatted / unprovisioned (`G5`).

use badger_abi::LanguageTag;
use badger_compositor::{
    DisplayScale, FirstBootCompositor, FirstBootScene, FixedText, Framebuffer, InputEvent,
    InstallerChrome, InstallerLanguage, InstallerPillAction, InstallerPillLayout,
    InstallerPowerAction, InstallerStatusBar, Rect, ScaledFramebuffer, SetupChrome, SetupCommand,
    SetupFields, SetupFocus, SetupInputControls, SetupStatus, VisualPreferences,
};
use badger_core::PowerTransition;

use crate::accounts::{AccountName, AccountNameBuffer, PassphraseBuffer};
use crate::{KeyboardLayout, ScreenSize};

/// Linear, zeroizing credentials submitted once from [`FirstBootGate`] to format persistent
/// storage and create the Device Owner account.
pub struct FirstBootCredentials {
    owner_name: AccountName,
    passphrase: PassphraseBuffer,
}

impl FirstBootCredentials {
    /// Validated Device Owner display name.
    #[must_use]
    pub const fn owner_name(&self) -> AccountName {
        self.owner_name
    }

    /// Borrowed Device Owner passphrase bytes (zeroized automatically on [`Drop`]).
    #[must_use]
    pub fn passphrase(&self) -> &[u8] {
        self.passphrase.as_bytes()
    }
}

/// Typed outcome emitted when applying an [`InputEvent`] to [`FirstBootGate`].
pub enum FirstBootOutcome {
    /// Input had no visible or state effect.
    Unchanged,
    /// Setup form or status-bar state changed and requires repainting.
    Changed,
    /// Valid Device Owner name and confirmed passphrase submitted.
    Submitted(FirstBootCredentials),
    /// User confirmed Restart or Shut Down from the shared Trusted-Path Power modal.
    Power(PowerTransition),
}

struct FirstBootForm {
    name: AccountNameBuffer,
    passphrase: PassphraseBuffer,
    confirm: PassphraseBuffer,
    storage_label: &'static str,
}

impl FirstBootForm {
    const fn empty(storage_label: &'static str) -> Self {
        Self {
            name: AccountNameBuffer::empty(),
            passphrase: PassphraseBuffer::empty(),
            confirm: PassphraseBuffer::empty(),
            storage_label,
        }
    }

    fn fields(&self) -> SetupFields<'_> {
        SetupFields::new(
            self.name.as_str(),
            self.passphrase.len(),
            self.confirm.len(),
            self.storage_label,
        )
    }

    fn push_char(&mut self, focus: SetupFocus, ch: char) -> bool {
        match focus {
            SetupFocus::OwnerName => self.name.push_char(ch),
            SetupFocus::Passphrase => self.passphrase.push_char(ch),
            SetupFocus::ConfirmPassphrase => self.confirm.push_char(ch),
            SetupFocus::CreateButton => false,
        }
    }

    fn pop_char(&mut self, focus: SetupFocus) -> bool {
        match focus {
            SetupFocus::OwnerName => self.name.pop(),
            SetupFocus::Passphrase => self.passphrase.pop(),
            SetupFocus::ConfirmPassphrase => self.confirm.pop(),
            SetupFocus::CreateButton => false,
        }
    }

    fn clear_field(&mut self, focus: SetupFocus) -> bool {
        match focus {
            SetupFocus::OwnerName => self.name.clear(),
            SetupFocus::Passphrase => {
                let had = !self.passphrase.is_empty();
                self.passphrase.zeroize();
                had
            }
            SetupFocus::ConfirmPassphrase => {
                let had = !self.confirm.is_empty();
                self.confirm.zeroize();
                had
            }
            SetupFocus::CreateButton => false,
        }
    }

    fn scrub_passphrases(&mut self) {
        self.passphrase.zeroize();
        self.confirm.zeroize();
    }

    fn take_credentials(&mut self) -> Result<FirstBootCredentials, (SetupStatus, SetupFocus)> {
        let Ok(owner_name) = self.name.parse() else {
            return Err((SetupStatus::EmptyName, SetupFocus::OwnerName));
        };
        if self.passphrase.is_empty() {
            return Err((SetupStatus::EmptyPassphrase, SetupFocus::Passphrase));
        }
        if !self.passphrase.matches(&self.confirm) {
            self.confirm.zeroize();
            return Err((
                SetupStatus::PassphraseMismatch,
                SetupFocus::ConfirmPassphrase,
            ));
        }
        let passphrase = self.passphrase.take();
        self.confirm.zeroize();
        Ok(FirstBootCredentials {
            owner_name,
            passphrase,
        })
    }
}

/// Hardware-blind First-Boot Device Owner Setup state machine rendered via [`FirstBootCompositor`]
/// strictly when persistent Partition 4 is empty / uninitialized (strictly 5 cohesive fields).
pub struct FirstBootGate {
    form: FirstBootForm,
    focus: SetupFocus,
    bar: InstallerStatusBar,
    status: SetupStatus,
    visual: VisualPreferences,
}

impl FirstBootGate {
    /// Code-free primary constructor.
    const fn from_parts(
        form: FirstBootForm,
        focus: SetupFocus,
        bar: InstallerStatusBar,
        status: SetupStatus,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            form,
            focus,
            bar,
            status,
            visual,
        }
    }

    /// Secondary constructor displaying `storage_label` (e.g. `"SATA AHCI PARTITION 4"`).
    #[must_use]
    pub const fn new(storage_label: &'static str, visual: VisualPreferences) -> Self {
        Self::from_parts(
            FirstBootForm::empty(storage_label),
            SetupFocus::OwnerName,
            InstallerStatusBar::new(
                InstallerChrome::Card,
                InstallerLanguage::English,
                FixedText::empty(),
            ),
            SetupStatus::Ready,
            visual,
        )
    }

    /// Currently active First-Boot UI language (`EN` or `DE`).
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.bar.language().tag()
    }

    /// Active keyboard layout synchronized automatically with [`Self::language`].
    #[must_use]
    pub fn keyboard_layout(&self) -> KeyboardLayout {
        KeyboardLayout::for_language(self.language())
    }

    /// Active visual preferences (theme, text scale, and display scale).
    #[must_use]
    pub const fn visual(&self) -> VisualPreferences {
        self.visual
    }

    /// Current First-Boot validation or provisioning status.
    #[must_use]
    pub const fn status(&self) -> SetupStatus {
        self.status
    }

    /// Updates the `HH:MM` wall-clock text shown in the shared top-left Status Pill, returning
    /// `true` only when the displayed clock text changed.
    pub fn update_clock(&mut self, clock: &str) -> bool {
        if self.bar.clock() == clock {
            return false;
        }
        self.bar = InstallerStatusBar::with_clock(self.bar.chrome(), self.bar.language(), clock);
        true
    }

    /// Records a storage format/persistence error so the user can retry or power off cleanly.
    pub fn report_storage_error(&mut self) {
        self.status = SetupStatus::StorageError;
        self.form.scrub_passphrases();
        self.focus = SetupFocus::OwnerName;
        self.bar = self.bar.with_chrome(InstallerChrome::Card);
    }

    /// Processes one semantic [`InputEvent`] against the First-Boot Setup screen.
    pub fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> FirstBootOutcome {
        let scale = self.visual.display_scale();
        let logical_screen = ScreenSize::new(
            scale.to_logical_len(screen.width()),
            scale.to_logical_len(screen.height()),
        );
        let logical_event = match event {
            InputEvent::PointerClick { x, y } => {
                let (lx, ly) = scale.to_logical_point(x, y);
                InputEvent::PointerClick { x: lx, y: ly }
            }
            other => other,
        };
        let pill_layout = InstallerPillLayout::for_clock(self.bar.clock());
        let controls = SetupInputControls::for_screen_scaled(
            logical_screen.bounds(),
            pill_layout,
            self.bar.chrome(),
            self.visual.ui_scale(),
        );
        let Some(cmd) = controls.command(self.focus, logical_event) else {
            return FirstBootOutcome::Unchanged;
        };
        match cmd {
            SetupCommand::TypeChar(ch) => {
                if self.form.push_char(self.focus, ch) {
                    if self.status.is_error() {
                        self.status = SetupStatus::Ready;
                    }
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::Backspace => {
                if self.form.pop_char(self.focus) {
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::ClearField => {
                let changed = self.form.clear_field(self.focus);
                if changed || self.status.is_error() {
                    self.status = SetupStatus::Ready;
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::CycleFocus => self.set_focus(self.focus.next()),
            SetupCommand::FocusField(target) => self.set_focus(target),
            SetupCommand::CycleLanguage => self.cycle_language(),
            SetupCommand::CycleTheme => {
                self.visual = self.visual.cycle_theme();
                FirstBootOutcome::Changed
            }
            SetupCommand::FocusStatusPill => {
                self.set_bar_chrome(InstallerChrome::focus_status_pill())
            }
            SetupCommand::FocusCard => self.set_bar_chrome(InstallerChrome::Card),
            SetupCommand::StepStatusPill(dir) => {
                self.set_bar_chrome(self.bar.chrome().step_pill(dir))
            }
            SetupCommand::ConfirmStatusPill => match self.bar.chrome().pill_action() {
                Some(InstallerPillAction::Language) => self.cycle_language(),
                Some(InstallerPillAction::Power) => {
                    self.set_bar_chrome(InstallerChrome::open_power_modal())
                }
                None => FirstBootOutcome::Unchanged,
            },
            SetupCommand::OpenPowerModal => {
                self.set_bar_chrome(InstallerChrome::open_power_modal())
            }
            SetupCommand::StepPowerModal(dir) => {
                self.set_bar_chrome(self.bar.chrome().step_power_modal(dir))
            }
            SetupCommand::DismissPowerModal => self.set_bar_chrome(InstallerChrome::Card),
            SetupCommand::ConfirmPowerModal => {
                let Some(action) = self.bar.chrome().selected_power_action() else {
                    return FirstBootOutcome::Unchanged;
                };
                self.resolve_power(action)
            }
            SetupCommand::SelectPowerAction(action) => self.resolve_power(action),
            SetupCommand::AdvanceOrSubmit => match self.focus {
                SetupFocus::OwnerName => self.set_focus(SetupFocus::Passphrase),
                SetupFocus::Passphrase => self.set_focus(SetupFocus::ConfirmPassphrase),
                SetupFocus::ConfirmPassphrase | SetupFocus::CreateButton => self.submit(),
            },
            SetupCommand::Submit => self.submit(),
        }
    }

    fn set_focus(&mut self, next: SetupFocus) -> FirstBootOutcome {
        let changed = self.focus != next || !self.bar.chrome().is_card();
        self.focus = next;
        self.bar = self.bar.with_chrome(InstallerChrome::Card);
        if changed {
            FirstBootOutcome::Changed
        } else {
            FirstBootOutcome::Unchanged
        }
    }

    fn set_bar_chrome(&mut self, next: InstallerChrome) -> FirstBootOutcome {
        if self.bar.chrome() == next {
            FirstBootOutcome::Unchanged
        } else {
            self.bar = self.bar.with_chrome(next);
            FirstBootOutcome::Changed
        }
    }

    fn cycle_language(&mut self) -> FirstBootOutcome {
        self.bar = self.bar.with_language(self.bar.language().toggle());
        FirstBootOutcome::Changed
    }

    fn resolve_power(&mut self, action: InstallerPowerAction) -> FirstBootOutcome {
        self.bar = self.bar.with_chrome(InstallerChrome::Card);
        match action {
            InstallerPowerAction::Cancel => FirstBootOutcome::Changed,
            InstallerPowerAction::Restart => FirstBootOutcome::Power(PowerTransition::Restart),
            InstallerPowerAction::ShutDown => FirstBootOutcome::Power(PowerTransition::PowerOff),
        }
    }

    fn submit(&mut self) -> FirstBootOutcome {
        match self.form.take_credentials() {
            Ok(creds) => FirstBootOutcome::Submitted(creds),
            Err((status, focus)) => {
                self.status = status;
                self.focus = focus;
                self.bar = self.bar.with_chrome(InstallerChrome::Card);
                FirstBootOutcome::Changed
            }
        }
    }

    /// Renders this First-Boot Setup frame into `fb`, returning the minimal dirty rect.
    #[inline(never)]
    pub fn render_into(&self, mut fb: &mut dyn Framebuffer) -> Option<Rect> {
        let scale = self.visual.display_scale();
        let scene = FirstBootScene::for_language(
            self.form.fields(),
            self.status,
            SetupChrome::new(self.focus, self.bar.chrome()),
            self.bar.clock(),
            self.language(),
            self.visual
                .with_display_scale(DisplayScale::native())
                .resolved_theme(),
        );
        if scale.factor() > 1 {
            let mut scaled = ScaledFramebuffer::new(fb, scale);
            FirstBootCompositor::new()
                .render(&scene, &mut scaled)
                .dirty()
        } else {
            FirstBootCompositor::new().render(&scene, &mut fb).dirty()
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::LanguageTag;
    use badger_compositor::{InstallerPillGeometry, InstallerPillLayout, KeyCode};
    use badger_core::PowerTransition;

    use super::*;

    #[test]
    fn first_boot_gate_shares_status_pill_language_clock_and_power_modal() {
        let screen = ScreenSize::new(640, 360);
        let mut gate = FirstBootGate::new("SATA AHCI PARTITION 4", VisualPreferences::standard());
        assert_eq!(gate.language(), LanguageTag::EN);
        assert_eq!(gate.keyboard_layout(), KeyboardLayout::UsQwerty);
        assert!(gate.update_clock("14:25"));
        assert!(!gate.update_clock("14:25"));

        // Click the shared Status Pill language badge -> toggles EN <-> DE + QWERTZ.
        let pill =
            InstallerPillGeometry::compute(screen.bounds(), InstallerPillLayout::ClockAndActions)
                .expect("pill geometry");
        let lang_btn = pill.language_button().expect("language button");
        assert!(matches!(
            gate.apply(
                InputEvent::PointerClick {
                    x: lang_btn.x() + 2,
                    y: lang_btn.y() + 2,
                },
                screen,
            ),
            FirstBootOutcome::Changed
        ));
        assert_eq!(gate.language(), LanguageTag::DE);
        assert_eq!(gate.keyboard_layout(), KeyboardLayout::DeQwertz);

        // Alt+P opens shared Trusted-Path Power modal; Enter confirms Restart.
        assert!(matches!(
            gate.apply(InputEvent::alt('p'), screen),
            FirstBootOutcome::Changed
        ));
        assert!(matches!(
            gate.apply(InputEvent::plain(KeyCode::Enter), screen),
            FirstBootOutcome::Power(PowerTransition::Restart)
        ));
    }

    #[test]
    fn first_boot_gate_accepts_german_utf8_name_and_passphrase_with_clean_backspace() {
        let screen = ScreenSize::new(640, 360);
        let mut gate = FirstBootGate::new("SATA AHCI PARTITION 4", VisualPreferences::standard());

        for ch in "Jürgenx".chars() {
            assert!(matches!(
                gate.apply(InputEvent::typed(ch), screen),
                FirstBootOutcome::Changed
            ));
        }
        assert!(matches!(
            gate.apply(InputEvent::plain(KeyCode::Backspace), screen),
            FirstBootOutcome::Changed
        ));
        let _ = gate.apply(InputEvent::plain(KeyCode::Enter), screen);

        for ch in "käse-ßö".chars() {
            assert!(matches!(
                gate.apply(InputEvent::typed(ch), screen),
                FirstBootOutcome::Changed
            ));
        }
        // Backspace removes the entire 2-byte 'ö' character cleanly.
        assert!(matches!(
            gate.apply(InputEvent::plain(KeyCode::Backspace), screen),
            FirstBootOutcome::Changed
        ));
        let _ = gate.apply(InputEvent::plain(KeyCode::Enter), screen);

        for ch in "käse-ß".chars() {
            assert!(matches!(
                gate.apply(InputEvent::typed(ch), screen),
                FirstBootOutcome::Changed
            ));
        }
        let creds = match gate.apply(InputEvent::plain(KeyCode::Enter), screen) {
            FirstBootOutcome::Submitted(c) => c,
            _ => panic!("expected FirstBootOutcome::Submitted"),
        };
        assert_eq!(creds.owner_name().as_str(), "Jürgen");
        assert_eq!(creds.passphrase(), "käse-ß".as_bytes());
    }
}
