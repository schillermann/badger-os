//! Hardware-blind System Installer state machine ([`InstallerWizard`]) coordinating the 3-step
//! Badger OS USB Installer & Updater UI (`Language` -> `Review` / `PreFlightError` ->
//! `Installing` -> `Complete` / `WriteError`) strictly over [`badger_compositor`] with zero
//! hardware dependencies (`R10`, `R14`).

use badger_abi::LanguageTag;
use badger_compositor::{
    Framebuffer, GatePowerMenuState, GatePowerOption, GateRenderReport, InputEvent,
    InstallerCommand, InstallerCompositor, InstallerDetail, InstallerInputControls, InstallerIssue,
    InstallerMode, InstallerPhase, InstallerProgress, InstallerScene, InstallerTarget,
    InstallerView, LanguageFocus, OutcomeFocus, PreFlightErrorFocus, ReviewFocus,
    VisualPreferences,
};
use badger_core::PowerTransition;

use crate::{KeyboardLayout, ScreenSize};

/// Honest algebraic hardware-probe outcome supplied into [`InstallerWizard`] by the board adapter
/// before entering the interactive Language Selection step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerProbe {
    /// USB update package and target internal SATA disk passed all pre-flight checks.
    Ready(InstallerTarget),
    /// Pre-flight probe failed; shown calmly in the user's selected language on Step 2 with an
    /// optional compact single-line technical diagnostic detail for COM1-less PCs.
    Unavailable {
        issue: InstallerIssue,
        detail: InstallerDetail,
    },
}

impl InstallerProbe {
    /// Secondary constructor for a pre-flight failure without extra technical detail.
    #[must_use]
    pub const fn unavailable(issue: InstallerIssue) -> Self {
        Self::Unavailable {
            issue,
            detail: InstallerDetail::empty(),
        }
    }

    /// Secondary constructor attaching a compact single-line technical diagnostic detail.
    #[must_use]
    pub const fn unavailable_with_detail(issue: InstallerIssue, detail: InstallerDetail) -> Self {
        Self::Unavailable { issue, detail }
    }
}

/// Typed outcome returned after applying one [`InputEvent`] to [`InstallerWizard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerOutcome {
    /// Input had no visible or state effect.
    Unchanged,
    /// Visual or selection state changed and requires repainting.
    Changed,
    /// User explicitly confirmed the installation/update on Step 2; host adapter should now run
    /// disk writes while forwarding progress into [`InstallerWizard::update_progress`].
    StartInstall,
    /// User confirmed Restart or Shut Down via action button or corner Power popover.
    Power(PowerTransition),
}

/// Hardware-blind System Installer state machine rendered via [`InstallerCompositor`]
/// (strictly 5 cohesive fields, zero hardware I/O).
pub struct InstallerWizard {
    probe: InstallerProbe,
    language: LanguageTag,
    view: InstallerView,
    power_menu: GatePowerMenuState,
    visual: VisualPreferences,
}

impl InstallerWizard {
    /// Code-free primary constructor.
    const fn from_parts(
        probe: InstallerProbe,
        language: LanguageTag,
        view: InstallerView,
        power_menu: GatePowerMenuState,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            probe,
            language,
            view,
            power_menu,
            visual,
        }
    }

    /// Secondary constructor starting on Step 1 (Language Selection) with English (`EN`) selected.
    #[must_use]
    pub const fn new(probe: InstallerProbe, visual: VisualPreferences) -> Self {
        Self::from_parts(
            probe,
            LanguageTag::EN,
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            GatePowerMenuState::Closed,
            visual,
        )
    }

    /// Currently selected installer UI language (`EN` or `DE`).
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Active keyboard layout synchronized automatically with [`Self::language`].
    #[must_use]
    pub fn keyboard_layout(&self) -> KeyboardLayout {
        KeyboardLayout::for_language(self.language)
    }

    /// Current algebraic installer step view.
    #[must_use]
    pub const fn view(&self) -> InstallerView {
        self.view
    }

    /// Processes one semantic [`InputEvent`] against the installer screen.
    pub fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> InstallerOutcome {
        let controls = InstallerInputControls::for_screen(screen.bounds(), self.power_menu);
        let Some(cmd) = controls.command(self.view, event) else {
            return InstallerOutcome::Unchanged;
        };
        match cmd {
            InstallerCommand::SelectLanguage(lang) => self.select_language(lang),
            InstallerCommand::SelectFocusedLanguage => self.select_focused_language(),
            InstallerCommand::ActivatePrimary => self.activate_primary(),
            InstallerCommand::GoBack => self.go_back(),
            InstallerCommand::RequestPowerOff => {
                self.power_menu = GatePowerMenuState::Closed;
                InstallerOutcome::Power(PowerTransition::PowerOff)
            }
            InstallerCommand::CycleFocus => self.update_view(self.view.cycle_focus()),
            InstallerCommand::StepFocus(dir) => self.update_view(self.view.step_focus(dir)),
            InstallerCommand::TogglePowerRegion => self.update_view(self.view.toggle_power_focus()),
            InstallerCommand::OpenPowerMenu => {
                if self.view.is_busy() {
                    return InstallerOutcome::Unchanged;
                }
                self.view = self.view.focus_power_trigger();
                self.power_menu = GatePowerMenuState::open();
                InstallerOutcome::Changed
            }
            InstallerCommand::StepPowerMenu(dir) => {
                self.power_menu = self.power_menu.step(dir);
                InstallerOutcome::Changed
            }
            InstallerCommand::DismissPowerMenu => {
                self.power_menu = GatePowerMenuState::Closed;
                InstallerOutcome::Changed
            }
            InstallerCommand::ConfirmPowerMenu => {
                let Some(option) = self.power_menu.selected_option() else {
                    return InstallerOutcome::Unchanged;
                };
                self.resolve_power(option)
            }
            InstallerCommand::SelectPowerOption(option) => self.resolve_power(option),
        }
    }

    /// Updates the Step 3 progress bar, returning `true` when the visual state changed.
    pub fn update_progress(&mut self, progress: InstallerProgress) -> bool {
        let InstallerView::Installing {
            target,
            progress: current,
        } = self.view
        else {
            return false;
        };
        if current == progress {
            return false;
        }
        self.view = InstallerView::Installing { target, progress };
        true
    }

    /// Transitions Step 3 (`Installing`) cleanly to Step 3 (`Complete`).
    pub fn report_complete(&mut self, active_slot: &'static str, mode: InstallerMode) {
        self.power_menu = GatePowerMenuState::Closed;
        self.view = InstallerView::Complete {
            active_slot,
            mode,
            focus: OutcomeFocus::Restart,
        };
    }

    /// Transitions Step 3 (`Installing`) to Step 3 (`WriteError`) preserving `mode` so recovery
    /// copy remains factually accurate for Fresh Install vs. A/B Update.
    pub fn report_failure(&mut self, issue: InstallerIssue, mode: InstallerMode) {
        self.report_failure_with_detail(issue, mode, InstallerDetail::empty());
    }

    /// Transitions Step 3 (`Installing`) to Step 3 (`WriteError`) with a compact single-line
    /// technical diagnostic detail shown in muted typography (essential on COM1-less hardware).
    pub fn report_failure_with_detail(
        &mut self,
        issue: InstallerIssue,
        mode: InstallerMode,
        detail: InstallerDetail,
    ) {
        self.power_menu = GatePowerMenuState::Closed;
        self.view = InstallerView::WriteError {
            issue,
            mode,
            detail,
            focus: OutcomeFocus::Restart,
        };
    }

    /// Renders the current installer frame directly onto `fb` using [`InstallerCompositor`]
    /// (zero ad-hoc wrapper; preserves hardware-accelerated `fill_rect` / `blend_pixel` / `blit_row`).
    #[inline(never)]
    pub fn render_into(&self, mut fb: &mut dyn Framebuffer) -> GateRenderReport {
        let scene = InstallerScene::for_language(
            self.view,
            self.power_menu,
            self.language,
            self.visual.resolved_theme(),
        );
        InstallerCompositor::new().render(&scene, &mut fb)
    }

    fn update_view(&mut self, next: InstallerView) -> InstallerOutcome {
        let had_menu = self.power_menu.is_open();
        self.power_menu = GatePowerMenuState::Closed;
        if next != self.view || had_menu {
            self.view = next;
            InstallerOutcome::Changed
        } else {
            InstallerOutcome::Unchanged
        }
    }

    fn select_language(&mut self, lang: LanguageTag) -> InstallerOutcome {
        let normalized = if lang.matches_base(LanguageTag::DE) {
            LanguageTag::DE
        } else {
            LanguageTag::EN
        };
        let next = InstallerView::Language {
            selected: normalized,
            focus: LanguageFocus::for_language(normalized),
        };
        if self.language == normalized && self.view == next && !self.power_menu.is_open() {
            return InstallerOutcome::Unchanged;
        }
        self.language = normalized;
        self.view = next;
        self.power_menu = GatePowerMenuState::Closed;
        InstallerOutcome::Changed
    }

    fn select_focused_language(&mut self) -> InstallerOutcome {
        let InstallerView::Language { focus, .. } = self.view else {
            return InstallerOutcome::Unchanged;
        };
        if let Some(lang) = focus.option_language() {
            self.select_language(lang)
        } else if focus == LanguageFocus::Continue {
            self.activate_primary()
        } else {
            InstallerOutcome::Unchanged
        }
    }

    fn activate_primary(&mut self) -> InstallerOutcome {
        self.power_menu = GatePowerMenuState::Closed;
        match self.view {
            InstallerView::Language { .. } => {
                self.view = match self.probe {
                    InstallerProbe::Ready(target) => InstallerView::Review {
                        target,
                        focus: ReviewFocus::Confirm,
                    },
                    InstallerProbe::Unavailable { issue, detail } => {
                        InstallerView::PreFlightError {
                            issue,
                            detail,
                            focus: PreFlightErrorFocus::Restart,
                        }
                    }
                };
                InstallerOutcome::Changed
            }
            InstallerView::Review { target, .. } => {
                self.view = InstallerView::Installing {
                    target,
                    progress: InstallerProgress::new(InstallerPhase::PreparingBootloader, 0),
                };
                InstallerOutcome::StartInstall
            }
            InstallerView::PreFlightError { .. }
            | InstallerView::Complete { .. }
            | InstallerView::WriteError { .. } => InstallerOutcome::Power(PowerTransition::Restart),
            InstallerView::Installing { .. } => InstallerOutcome::Unchanged,
        }
    }

    fn go_back(&mut self) -> InstallerOutcome {
        self.power_menu = GatePowerMenuState::Closed;
        match self.view {
            InstallerView::Review { .. } | InstallerView::PreFlightError { .. } => {
                self.view = InstallerView::Language {
                    selected: self.language,
                    focus: LanguageFocus::for_language(self.language),
                };
                InstallerOutcome::Changed
            }
            _ => InstallerOutcome::Unchanged,
        }
    }

    fn resolve_power(&mut self, option: GatePowerOption) -> InstallerOutcome {
        self.power_menu = GatePowerMenuState::Closed;
        match option {
            GatePowerOption::Cancel => InstallerOutcome::Changed,
            GatePowerOption::Restart => InstallerOutcome::Power(PowerTransition::Restart),
            GatePowerOption::ShutDown => InstallerOutcome::Power(PowerTransition::PowerOff),
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{
        InstallerGeometry, InstallerVersion, KeyCode, KeyStroke, PixelChecksum, SliceFramebuffer,
    };

    use super::*;

    fn sample_target() -> InstallerTarget {
        InstallerTarget::new(
            InstallerVersion::new(0, 1, 1),
            244_198,
            244_068,
            InstallerMode::FreshInstall,
        )
    }

    #[test]
    fn tab_through_german_to_continue_keeps_english_selected() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );
        assert_eq!(wizard.language(), LanguageTag::EN);

        // Tab onto German -> focus moves, but English stays selected!
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Tab)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::EN);
        assert_eq!(wizard.keyboard_layout(), KeyboardLayout::UsQwerty);
        assert_eq!(
            wizard.view(),
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::German,
            }
        );

        // Tab onto Continue -> Enter advances to Review still in English!
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Tab)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::EN);
        assert!(matches!(wizard.view(), InstallerView::Review { .. }));
    }

    #[test]
    fn space_selects_german_syncs_qwertz_and_completes_full_install_flow() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );

        // Focus German with ArrowDown (selection still EN), then Space selects DE + QWERTZ.
        assert_eq!(
            wizard.apply(
                InputEvent::Key(KeyStroke::plain(KeyCode::ArrowDown)),
                screen,
            ),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::EN);
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::typed(' ')), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::DE);
        assert_eq!(wizard.keyboard_layout(), KeyboardLayout::DeQwertz);

        // Enter on already-selected German advances to Review in German.
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Changed
        );
        assert!(matches!(
            wizard.view(),
            InstallerView::Review {
                focus: ReviewFocus::Confirm,
                ..
            }
        ));

        // Escape goes back to Language preserving German.
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Escape)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.view(),
            InstallerView::Language {
                selected: LanguageTag::DE,
                focus: LanguageFocus::German,
            }
        );

        // Re-enter Review and confirm -> emits StartInstall and locks into Installing.
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::StartInstall
        );
        assert!(wizard.view().is_busy());
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Unchanged
        );

        let p50 = InstallerProgress::new(InstallerPhase::WritingSystem, 50);
        assert!(wizard.update_progress(p50));
        assert!(!wizard.update_progress(p50));

        wizard.report_complete("Slot A", InstallerMode::FreshInstall);
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Power(PowerTransition::Restart)
        );
        let geom = InstallerGeometry::compute(screen.bounds());
        assert_eq!(
            wizard.apply(
                InputEvent::PointerClick {
                    x: geom.secondary_button().x() + 5,
                    y: geom.secondary_button().y() + 5,
                },
                screen,
            ),
            InstallerOutcome::Power(PowerTransition::PowerOff)
        );
    }

    #[test]
    fn preflight_error_offers_back_shutdown_and_restart_directly_on_card() {
        let screen = ScreenSize::new(520, 360);
        let detail = InstallerDetail::from_args(format_args!(
            "AHCI timeout ci=0x1 tfd=0x80 is=0x0 ssts=0x103"
        ));
        let mut wizard = InstallerWizard::new(
            InstallerProbe::unavailable_with_detail(InstallerIssue::NoTargetDisk, detail),
            VisualPreferences::standard(),
        );
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.view(),
            InstallerView::PreFlightError {
                issue: InstallerIssue::NoTargetDisk,
                detail,
                focus: PreFlightErrorFocus::Restart,
            }
        );

        let geom = InstallerGeometry::compute(screen.bounds());
        assert_eq!(
            wizard.apply(
                InputEvent::PointerClick {
                    x: geom.tri_button(1).x() + 5,
                    y: geom.tri_button(1).y() + 5,
                },
                screen,
            ),
            InstallerOutcome::Power(PowerTransition::PowerOff)
        );
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Escape)), screen),
            InstallerOutcome::Changed
        );
        assert!(matches!(wizard.view(), InstallerView::Language { .. }));

        let mut pixels = [0u32; 520 * 360];
        let mut fb = SliceFramebuffer::new(&mut pixels, 520, 360).unwrap();
        let report = wizard.render_into(&mut fb);
        assert!(report.pixels_written() > 0);
        assert_ne!(PixelChecksum::new(&pixels).value(), 0);
    }

    #[test]
    fn write_failure_preserves_install_mode_and_offers_restart_or_shutdown() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );
        let _ = wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen);
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::StartInstall
        );
        let detail = InstallerDetail::from_args(format_args!("SHA-256 readback mismatch"));
        wizard.report_failure_with_detail(
            InstallerIssue::VerifyFailed,
            InstallerMode::FreshInstall,
            detail,
        );
        assert_eq!(
            wizard.view(),
            InstallerView::WriteError {
                issue: InstallerIssue::VerifyFailed,
                mode: InstallerMode::FreshInstall,
                detail,
                focus: OutcomeFocus::Restart,
            }
        );
        let geom = InstallerGeometry::compute(screen.bounds());
        assert_eq!(
            wizard.apply(
                InputEvent::PointerClick {
                    x: geom.secondary_button().x() + 5,
                    y: geom.secondary_button().y() + 5,
                },
                screen,
            ),
            InstallerOutcome::Power(PowerTransition::PowerOff)
        );
    }
}
