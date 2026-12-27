//! Hardware-blind First-Boot Device Owner Setup state machine ([`FirstBootGate`]),
//! rendered strictly once when persistent storage is still unformatted / unprovisioned (`G5`).

use badger_compositor::{
    FirstBootCompositor, FirstBootScene, Framebuffer, GatePowerMenuState, GatePowerOption,
    InputEvent, Rect, SetupChrome, SetupCommand, SetupFields, SetupFocus, SetupInputControls,
    SetupStatus, VisualPreferences,
};
use badger_core::PowerTransition;

use crate::accounts::{AccountName, AccountNameBuffer, PassphraseBuffer};
use crate::ScreenSize;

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
    /// Setup form state changed and requires repainting.
    Changed,
    /// Valid Device Owner name and confirmed passphrase submitted.
    Submitted(FirstBootCredentials),
    /// User confirmed Restart or Shut Down from the top-left Power popover.
    Power(PowerTransition),
}

struct FirstBootForm {
    name: AccountNameBuffer,
    passphrase: PassphraseBuffer,
    confirm: PassphraseBuffer,
}

impl FirstBootForm {
    const fn empty() -> Self {
        Self {
            name: AccountNameBuffer::empty(),
            passphrase: PassphraseBuffer::empty(),
            confirm: PassphraseBuffer::empty(),
        }
    }

    fn fields<'a>(&'a self, storage_label: &'a str) -> SetupFields<'a> {
        SetupFields::new(
            self.name.as_str(),
            self.passphrase.len(),
            self.confirm.len(),
            storage_label,
        )
    }

    fn push_char(&mut self, focus: SetupFocus, ch: char) -> bool {
        match focus {
            SetupFocus::OwnerName => self.name.push_ascii(ch),
            SetupFocus::Passphrase => self.passphrase.push_ascii(ch),
            SetupFocus::ConfirmPassphrase => self.confirm.push_ascii(ch),
            _ => false,
        }
    }

    fn pop_char(&mut self, focus: SetupFocus) -> bool {
        match focus {
            SetupFocus::OwnerName => self.name.pop(),
            SetupFocus::Passphrase => self.passphrase.pop(),
            SetupFocus::ConfirmPassphrase => self.confirm.pop(),
            _ => false,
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
            _ => false,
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
/// strictly when persistent Partition 4 is empty / uninitialized (strictly 5 cohesive attributes).
pub struct FirstBootGate {
    form: FirstBootForm,
    chrome: SetupChrome,
    status: SetupStatus,
    storage_label: &'static str,
    visual: VisualPreferences,
}

impl FirstBootGate {
    /// Code-free primary constructor.
    const fn from_parts(
        form: FirstBootForm,
        chrome: SetupChrome,
        status: SetupStatus,
        storage_label: &'static str,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            form,
            chrome,
            status,
            storage_label,
            visual,
        }
    }

    /// Secondary constructor displaying `storage_label` (e.g. `"SATA AHCI PARTITION 4"`).
    #[must_use]
    pub const fn new(storage_label: &'static str, visual: VisualPreferences) -> Self {
        Self::from_parts(
            FirstBootForm::empty(),
            SetupChrome::new(SetupFocus::OwnerName, GatePowerMenuState::Closed),
            SetupStatus::Ready,
            storage_label,
            visual,
        )
    }

    /// Current First-Boot validation or provisioning status.
    #[must_use]
    pub const fn status(&self) -> SetupStatus {
        self.status
    }

    /// Records a storage format/persistence error so the user can retry or power off cleanly.
    pub fn report_storage_error(&mut self) {
        self.status = SetupStatus::StorageError;
        self.form.scrub_passphrases();
        self.chrome = self.chrome.with_focus(SetupFocus::OwnerName);
    }

    /// Processes one semantic [`InputEvent`] against the First-Boot Setup screen.
    pub fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> FirstBootOutcome {
        let controls = SetupInputControls::for_screen_scaled(
            screen.bounds(),
            self.chrome.power_menu(),
            self.visual.ui_scale(),
        );
        let Some(cmd) = controls.command(self.chrome.focus(), event) else {
            return FirstBootOutcome::Unchanged;
        };
        match cmd {
            SetupCommand::TypeChar(ch) => {
                if self.form.push_char(self.chrome.focus(), ch) {
                    if self.status.is_error() {
                        self.status = SetupStatus::Ready;
                    }
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::Backspace => {
                if self.form.pop_char(self.chrome.focus()) {
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::ClearField => {
                let changed = self.form.clear_field(self.chrome.focus());
                if changed || self.status.is_error() {
                    self.status = SetupStatus::Ready;
                    FirstBootOutcome::Changed
                } else {
                    FirstBootOutcome::Unchanged
                }
            }
            SetupCommand::CycleFocus => self.update_chrome(self.chrome.next_focus()),
            SetupCommand::FocusField(target) => self.update_chrome(self.chrome.with_focus(target)),
            SetupCommand::ToggleRegion => self.update_chrome(self.chrome.toggle_region()),
            SetupCommand::OpenPowerMenu => self.update_chrome(self.chrome.open_power_menu()),
            SetupCommand::StepPowerMenu(dir) => {
                self.update_chrome(self.chrome.step_power_menu(dir))
            }
            SetupCommand::DismissPowerMenu => self.update_chrome(self.chrome.close_power_menu()),
            SetupCommand::ConfirmPowerMenu => {
                let Some(option) = self.chrome.power_menu().selected_option() else {
                    return FirstBootOutcome::Unchanged;
                };
                self.resolve_power(option)
            }
            SetupCommand::SelectPowerOption(option) => self.resolve_power(option),
            SetupCommand::AdvanceOrSubmit => match self.chrome.focus() {
                SetupFocus::OwnerName => {
                    self.update_chrome(self.chrome.with_focus(SetupFocus::Passphrase))
                }
                SetupFocus::Passphrase => {
                    self.update_chrome(self.chrome.with_focus(SetupFocus::ConfirmPassphrase))
                }
                _ => self.submit(),
            },
            SetupCommand::Submit => self.submit(),
        }
    }

    fn update_chrome(&mut self, next: SetupChrome) -> FirstBootOutcome {
        if next != self.chrome {
            self.chrome = next;
            FirstBootOutcome::Changed
        } else {
            FirstBootOutcome::Unchanged
        }
    }

    fn resolve_power(&mut self, option: GatePowerOption) -> FirstBootOutcome {
        self.chrome = self.chrome.close_power_menu();
        match option {
            GatePowerOption::Cancel => FirstBootOutcome::Changed,
            GatePowerOption::Restart => FirstBootOutcome::Power(PowerTransition::Restart),
            GatePowerOption::ShutDown => FirstBootOutcome::Power(PowerTransition::PowerOff),
        }
    }

    fn submit(&mut self) -> FirstBootOutcome {
        match self.form.take_credentials() {
            Ok(creds) => FirstBootOutcome::Submitted(creds),
            Err((status, focus)) => {
                self.status = status;
                self.chrome = self.chrome.with_focus(focus);
                FirstBootOutcome::Changed
            }
        }
    }

    /// Renders this First-Boot Setup frame into `fb`, returning the minimal dirty rect.
    #[inline(never)]
    pub fn render_into(&self, fb: &mut dyn Framebuffer) -> Option<Rect> {
        let scene = FirstBootScene::new(
            self.form.fields(self.storage_label),
            self.status,
            self.chrome,
            self.visual.resolved_theme(),
        );
        let mut surface = fb;
        FirstBootCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}
