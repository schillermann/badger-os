//! Hardware-blind System Installer state machine ([`InstallerWizard`]) coordinating the 3-step
//! Badger OS USB Installer & Updater UI (`Language` -> `Review` / `PreFlightError` ->
//! `Installing` -> `Complete` / `WriteError`) strictly over [`badger_compositor`] with zero
//! hardware dependencies (`R10`, `R14`).

use badger_abi::LanguageTag;
use badger_compositor::{
    DisplayScale, FixedText, Framebuffer, GateRenderReport, InputEvent, InstallerChrome,
    InstallerCommand, InstallerCompositor, InstallerDetail, InstallerInputControls, InstallerIssue,
    InstallerLanguage, InstallerMode, InstallerPhase, InstallerPillAction, InstallerPillLayout,
    InstallerPowerAction, InstallerProgress, InstallerScene, InstallerStatusBar, InstallerTarget,
    InstallerView, LanguageFocus, OutcomeFocus, PreFlightErrorFocus, ReviewFocus,
    ScaledFramebuffer, VisualPreferences,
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
/// (strictly 4 cohesive fields, zero hardware I/O).
pub struct InstallerWizard {
    probe: InstallerProbe,
    view: InstallerView,
    status: InstallerStatusBar,
    visual: VisualPreferences,
}

impl InstallerWizard {
    /// Code-free primary constructor.
    const fn from_parts(
        probe: InstallerProbe,
        view: InstallerView,
        status: InstallerStatusBar,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            probe,
            view,
            status,
            visual,
        }
    }

    /// Secondary constructor starting on Step 1 (Language Selection) with English (`EN`) selected.
    #[must_use]
    pub const fn new(probe: InstallerProbe, visual: VisualPreferences) -> Self {
        Self::from_parts(
            probe,
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerStatusBar::new(
                InstallerChrome::Card,
                InstallerLanguage::English,
                FixedText::empty(),
            ),
            visual,
        )
    }

    /// Currently selected installer UI language (`EN` or `DE`).
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.status.language().tag()
    }

    /// Active keyboard layout synchronized automatically with [`Self::language`].
    #[must_use]
    pub fn keyboard_layout(&self) -> KeyboardLayout {
        KeyboardLayout::for_language(self.language())
    }

    /// Returns `true` when external power requests (e.g. COM1 serial `[R]`/`[P]`) are permitted
    /// (locked out while disk writes are in flight).
    #[must_use]
    pub const fn accepts_power_requests(&self) -> bool {
        !self.view.is_busy()
    }

    /// Current algebraic installer step view.
    #[must_use]
    pub const fn view(&self) -> InstallerView {
        self.view
    }

    #[cfg(test)]
    const fn chrome(&self) -> InstallerChrome {
        self.status.chrome()
    }

    /// Active visual preferences (theme, text scale, and display scale) for the installer UI.
    #[must_use]
    pub const fn visual(&self) -> VisualPreferences {
        self.visual
    }

    /// Updates the `HH:MM` wall-clock text shown in the top-left Status Pill, returning `true`
    /// only when the displayed clock text changed.
    pub fn update_clock(&mut self, clock: &str) -> bool {
        if self.status.clock() == clock {
            return false;
        }
        self.status =
            InstallerStatusBar::with_clock(self.status.chrome(), self.status.language(), clock);
        true
    }

    /// Processes one semantic [`InputEvent`] against the installer screen.
    pub fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> InstallerOutcome {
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
        let pill_layout = InstallerPillLayout::for_state(self.view, self.status.clock());
        let controls = InstallerInputControls::for_screen(
            logical_screen.bounds(),
            pill_layout,
            self.status.chrome(),
        );
        let Some(cmd) = controls.command(self.view, logical_event) else {
            return InstallerOutcome::Unchanged;
        };
        match cmd {
            InstallerCommand::SelectLanguage(lang) => self.select_language(lang),
            InstallerCommand::CycleLanguage => self.cycle_language(),
            InstallerCommand::CycleTheme => {
                self.visual = self.visual.cycle_theme();
                InstallerOutcome::Changed
            }
            InstallerCommand::ActivatePrimary => self.activate_primary(),
            InstallerCommand::GoBack => self.go_back(),
            InstallerCommand::RequestPowerOff => {
                self.status = self.status.with_chrome(InstallerChrome::Card);
                InstallerOutcome::Power(PowerTransition::PowerOff)
            }
            InstallerCommand::CycleFocus => self.update_view(self.view.cycle_focus()),
            InstallerCommand::StepFocus(dir) => self.update_view(self.view.step_focus(dir)),
            InstallerCommand::FocusStatusPill => {
                self.set_chrome(InstallerChrome::focus_status_pill())
            }
            InstallerCommand::FocusCard => self.set_chrome(InstallerChrome::Card),
            InstallerCommand::StepStatusPill(dir) => {
                self.set_chrome(self.status.chrome().step_pill(dir))
            }
            InstallerCommand::ConfirmStatusPill => match self.status.chrome().pill_action() {
                Some(InstallerPillAction::Language) => self.cycle_language(),
                Some(InstallerPillAction::Power) => {
                    self.set_chrome(InstallerChrome::open_power_modal())
                }
                None => InstallerOutcome::Unchanged,
            },
            InstallerCommand::OpenPowerModal => {
                self.set_chrome(InstallerChrome::open_power_modal())
            }
            InstallerCommand::StepPowerModal(dir) => {
                self.set_chrome(self.status.chrome().step_power_modal(dir))
            }
            InstallerCommand::DismissPowerModal => self.set_chrome(InstallerChrome::Card),
            InstallerCommand::ConfirmPowerModal => {
                let Some(action) = self.status.chrome().selected_power_action() else {
                    return InstallerOutcome::Unchanged;
                };
                self.resolve_power(action)
            }
            InstallerCommand::SelectPowerAction(action) => self.resolve_power(action),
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
        self.status = self.status.with_chrome(InstallerChrome::Card);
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
        self.status = self.status.with_chrome(InstallerChrome::Card);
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
        let scale = self.visual.display_scale();
        let scene = InstallerScene::for_language(
            self.view,
            self.status.chrome(),
            self.status.clock(),
            self.language(),
            self.visual
                .with_display_scale(DisplayScale::native())
                .resolved_theme(),
        );
        if scale.factor() > 1 {
            let mut scaled = ScaledFramebuffer::new(fb, scale);
            InstallerCompositor::new().render(&scene, &mut scaled)
        } else {
            InstallerCompositor::new().render(&scene, &mut fb)
        }
    }

    fn set_chrome(&mut self, next: InstallerChrome) -> InstallerOutcome {
        if self.status.chrome() == next {
            InstallerOutcome::Unchanged
        } else {
            self.status = self.status.with_chrome(next);
            InstallerOutcome::Changed
        }
    }

    fn update_view(&mut self, next: InstallerView) -> InstallerOutcome {
        let chrome_changed = !self.status.chrome().is_card();
        self.status = self.status.with_chrome(InstallerChrome::Card);
        if next != self.view || chrome_changed {
            self.view = next;
            InstallerOutcome::Changed
        } else {
            InstallerOutcome::Unchanged
        }
    }

    fn select_language(&mut self, lang: InstallerLanguage) -> InstallerOutcome {
        let next = InstallerView::Language {
            selected: lang.tag(),
            focus: LanguageFocus::for_installer_language(lang),
        };
        if self.status.language() == lang && self.view == next && self.status.chrome().is_card() {
            return InstallerOutcome::Unchanged;
        }
        self.status = self
            .status
            .with_language(lang)
            .with_chrome(InstallerChrome::Card);
        self.view = next;
        InstallerOutcome::Changed
    }

    fn cycle_language(&mut self) -> InstallerOutcome {
        let next = self.status.language().toggle();
        self.status = self.status.with_language(next);
        self.view = self.view.with_language_selection(next.tag());
        InstallerOutcome::Changed
    }

    fn activate_primary(&mut self) -> InstallerOutcome {
        self.status = self.status.with_chrome(InstallerChrome::Card);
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
        self.status = self.status.with_chrome(InstallerChrome::Card);
        match self.view {
            InstallerView::Review { .. } | InstallerView::PreFlightError { .. } => {
                let lang = self.status.language();
                self.view = InstallerView::Language {
                    selected: lang.tag(),
                    focus: LanguageFocus::for_installer_language(lang),
                };
                InstallerOutcome::Changed
            }
            _ => InstallerOutcome::Unchanged,
        }
    }

    fn resolve_power(&mut self, action: InstallerPowerAction) -> InstallerOutcome {
        self.status = self.status.with_chrome(InstallerChrome::Card);
        match action {
            InstallerPowerAction::Restart => InstallerOutcome::Power(PowerTransition::Restart),
            InstallerPowerAction::ShutDown => InstallerOutcome::Power(PowerTransition::PowerOff),
            InstallerPowerAction::Cancel => InstallerOutcome::Changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{
        InstallerGeometry, InstallerVersion, KeyCode, KeyStroke, PixelChecksum, SliceFramebuffer,
        ThemeMode,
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
    fn enter_selects_german_in_list_syncs_qwertz_and_completes_full_install_flow() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );

        // Focus German with ArrowDown (selection still EN), then Enter selects DE + QWERTZ without leaving Step 1.
        assert_eq!(
            wizard.apply(
                InputEvent::Key(KeyStroke::plain(KeyCode::ArrowDown)),
                screen,
            ),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::EN);
        assert_eq!(
            wizard.apply(InputEvent::Key(KeyStroke::plain(KeyCode::Enter)), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::DE);
        assert_eq!(wizard.keyboard_layout(), KeyboardLayout::DeQwertz);
        assert_eq!(
            wizard.view(),
            InstallerView::Language {
                selected: LanguageTag::DE,
                focus: LanguageFocus::German,
            }
        );

        // ArrowDown onto Continue -> Enter advances to Review in German.
        assert_eq!(
            wizard.apply(
                InputEvent::Key(KeyStroke::plain(KeyCode::ArrowDown)),
                screen,
            ),
            InstallerOutcome::Changed
        );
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

        // Move to Continue, enter Review, and confirm -> emits StartInstall and locks into Installing.
        assert_eq!(
            wizard.apply(
                InputEvent::Key(KeyStroke::plain(KeyCode::ArrowDown)),
                screen,
            ),
            InstallerOutcome::Changed
        );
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
    fn status_pill_and_centered_power_modal_match_installed_desktop_navigation() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );

        // Alt+S focuses top-left Status Pill on Power (identical to desktop).
        assert_eq!(
            wizard.apply(InputEvent::alt('s'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::StatusPill(InstallerPillAction::Power)
        );

        // A steps left onto EN/DE language toggle; Enter switches to DE + syncs Step 1 selection.
        assert_eq!(
            wizard.apply(InputEvent::typed('a'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::StatusPill(InstallerPillAction::Language)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Enter), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.language(), LanguageTag::DE);
        assert_eq!(
            wizard.view(),
            InstallerView::Language {
                selected: LanguageTag::DE,
                focus: LanguageFocus::English,
            }
        );

        // H cycles theme while inside Status Pill.
        assert_eq!(
            wizard.apply(InputEvent::typed('h'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(wizard.visual().theme(), ThemeMode::Dark);

        // D steps onto Power; Enter opens the centered Trusted-Path Power modal.
        assert_eq!(
            wizard.apply(InputEvent::typed('d'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Enter), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::Restart)
        );

        // S steps from Restart to Shut Down; Enter confirms PowerOff.
        assert_eq!(
            wizard.apply(InputEvent::typed('s'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::ShutDown)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Enter), screen),
            InstallerOutcome::Power(PowerTransition::PowerOff)
        );
        assert_eq!(wizard.chrome(), InstallerChrome::Card);
    }

    #[test]
    fn installer_tab_cycles_status_pill_and_power_modal_options() {
        let screen = ScreenSize::new(1024, 600);
        let mut wizard = InstallerWizard::new(
            InstallerProbe::Ready(sample_target()),
            VisualPreferences::standard(),
        );

        // Alt+S focuses Status Pill; Tab cycles between Power and Language triggers.
        assert_eq!(
            wizard.apply(InputEvent::alt('s'), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::StatusPill(InstallerPillAction::Power)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Tab), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::StatusPill(InstallerPillAction::Language)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Tab), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::StatusPill(InstallerPillAction::Power)
        );

        // Enter opens Power modal; Tab cycles between Restart and Shut Down.
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Enter), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::Restart)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Tab), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::ShutDown)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Tab), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::Cancel)
        );
        assert_eq!(
            wizard.apply(InputEvent::plain(KeyCode::Tab), screen),
            InstallerOutcome::Changed
        );
        assert_eq!(
            wizard.chrome(),
            InstallerChrome::PowerModal(InstallerPowerAction::Restart)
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
        let geom = InstallerGeometry::compute(screen.bounds());
        assert_eq!(
            wizard.apply(
                InputEvent::PointerClick {
                    x: geom.continue_button().x() + 5,
                    y: geom.continue_button().y() + 5,
                },
                screen,
            ),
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

        assert!(wizard.update_clock("14:32"));
        assert!(!wizard.update_clock("14:32"));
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
        let geom = InstallerGeometry::compute(screen.bounds());
        let _ = wizard.apply(
            InputEvent::click(
                geom.continue_button().x() + 5,
                geom.continue_button().y() + 5,
            ),
            screen,
        );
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
