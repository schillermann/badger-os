//! # `badger-compositor`
//!
//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap ARGB8888 pixel
//! compositor for the Badger OS Classic PC Intent-First Desktop in strict Elegant Objects style:
//! - **Abstract Pixel Surface & Decorators** ([`Framebuffer`], [`Drawable`], [`PixelChecksum`],
//!   [`SliceFramebuffer`], [`FakeFramebuffer`], [`ClippedFramebuffer`],
//!   [`DirtyTrackedFramebuffer`], [`CountedFramebuffer`]).
//! - **Desktop Themes** ([`DesktopTheme`], [`ThemeMode`]).
//! - **Pure `no_std` Polymorphic [`Font`] & [`GlyphMap`] Subsystem + 2D [`Drawable`] Primitives**
//!   ([`Font`], [`GlyphMap`], [`BitmapGlyph`], [`BitmapFont`], [`ScaledFont`], [`SystemFont`],
//!   [`FakeFont`], [`UppercaseAsciiGlyphs`], [`LowercaseAsciiGlyphs`], [`PunctuationGlyphs`],
//!   [`LatinExtrasGlyphs`], [`FallbackGlyph`], [`DiagonalGradient`], [`RoundedBox`],
//!   [`RoundedOutline`], [`FilledDisc`], [`ProgressDots`]).
//! - **Composable `RenderLayer` Decorator Stack** ([`GradientCanvasLayer`],
//!   [`WorkspaceCardsLayer`], [`UiTreeLayer`], [`StatusRailLayer`], [`RailPeekLayer`],
//!   [`StatusPillLayer`], [`IntentOverlayLayer`], [`CommandBarLayer`], [`PowerModalLayer`], and
//!   [`DesktopCompositor`] facade) split into cohesive submodules.
//! - **Cohesive Scene & Controls Decorators** ([`DesktopScene`] with ≤ 5 attributes,
//!   [`IntentOverlay`], [`Chrome`], [`StatusTelemetry`], [`RailView`],
//!   [`DesktopControls`], [`DesktopKeyControls`], [`PowerModalControls`], [`PointerControls`]).
//! - **ADR-001 Declarative UI Trees + capability-gated `MediaSurface`** ([`UiTree`],
//!   [`UiTreeSource`], [`BoundedUiTree`], [`CapabilityGatedUiTree`], [`AuditedUiTree`],
//!   [`FrozenUiTree`], [`HeadedUiTree`], [`UiLayout`], [`UiFrame`], [`CardBody`]).

#![no_std]
#![forbid(unsafe_code)]

pub mod app;
mod font;
pub mod game;
pub mod hud;
pub mod keyboard;
pub mod layer;
pub mod modal;
pub mod scene;
pub mod shape;
pub mod surface;
pub mod theme;
pub mod ui;

pub use app::{
    AppAuditEvent, AppAuditLog, AppCommandSpec, AppHost, AppInput, AuditedAppHost, AutoSaveHost,
    CommandText, DefaultLocalized, FakeAppHost, FallbackLocalized, FixedClock, HostClock,
    LanguageEntry, LanguageTag, Localized, RingAppAuditLog, SharedClock, StandardVerb, TaskId,
    TaskKind, TickEffect, VerifiedAppHost, DEFAULT_APP_AUDIT_CAP, DEFAULT_AUTO_SAVE_IDLE_MS,
    DEFAULT_AUTO_SAVE_SLOTS,
};
pub use font::{
    BitmapFont, BitmapGlyph, DiagonalGradient, FakeFont, FallbackGlyph, FilledDisc, Font, GlyphMap,
    Latin1GlyphMap, LatinExtrasGlyphs, LowercaseAsciiGlyphs, ProgressDots, PunctuationGlyphs,
    RoundedBox, RoundedOutline, ScaledFont, SmoothFont, SystemFont, TextRun, UppercaseAsciiGlyphs,
};
pub use game::{ArcadeGame, FakeArcadeGame};
pub use hud::{
    GameHud, GameHudLayout, GameHudPainter, HudChampionBanner, HudFigureColors, HudLeaderboard,
    HudLeaderboardRow, HudLives, HudMatchSetup, HudMetric, HudNameEntry, HudOverlay, HudPlayerRow,
    HudPlayerStandings, HudSetupOption, HudSidebar, HudSidebarBoard, HudText, LifeIcon, HUD_BG,
    HUD_BORDER, HUD_LABEL, HUD_VALUE, MAX_HUD_LEADERBOARD_ROWS, MAX_HUD_METRICS,
    MAX_HUD_NAME_SLOTS, MAX_HUD_PLAYERS, MAX_HUD_SIDEBAR_ROWS, MAX_HUD_TEXT,
};
pub use keyboard::{
    KeyboardDock, KeyboardToggleButton, KeyboardVisibility, TouchId, TouchSwipe, VirtualKeyInput,
    VirtualKeyOutcome, VirtualKeyQuery, VirtualKeyboard, VirtualKeyboardLayout,
};
pub use layer::{
    CardBody, CommandBarLayer, DesktopCompositor, ErrorModalLayer, FirstBootCompositor,
    GateCanvasLayer, GateCardLayer, GateLayer, GatePowerLayer, GateRenderReport,
    GradientCanvasLayer, InstallerCanvasLayer, InstallerCardLayer, InstallerCompositor,
    InstallerLayer, InstallerPowerModalLayer, InstallerStatusPillLayer, IntentOverlayLayer,
    PowerModalLayer, RailPeekLayer, RealmGateCompositor, RenderLayer, RenderReport, SearchBarLayer,
    ShortcutPopupLayer, StatusPillLayer, StatusRailLayer, UiTreeLayer, WorkspaceCardsLayer,
};
pub use modal::{
    ModalButtonFrame, ModalCard, ModalFrame, ModalMetrics, ModalTitle, MODAL_ACCENT,
    MODAL_ACCENT_SOFT, MODAL_ACTIVE_RING, MODAL_BG, MODAL_BORDER, MODAL_BUTTON_BG,
    MODAL_DANGER_BORDER, MODAL_DANGER_FILL, MODAL_DIVIDER, MODAL_TEXT_PRIMARY,
    MODAL_TEXT_SECONDARY,
};
pub use scene::{
    AbsentControls, AbsentGateControls, AbsentInstallerControls, AltShortcutControls,
    AppScopedHints, AudioTelemetry, BannerCopy, BusyLockControls, CappedHints, CardHeaderControls,
    CardHeaderPointerControls, CardTags, Chrome, ClampedListNav, CommandBarContent, CommandHints,
    ControlsChain, CyclicListNav, DesktopCommand, DesktopControls, DesktopKeyControls,
    DesktopLayoutMetrics, DesktopScene, DesktopStrings, DirectRegionControls, DiskSizeLabel,
    ErrorModalControls, ErrorModalHints, ErrorModalState, ErrorModalText, ErrorNoticeKind,
    FirstBootScene, FixedText, FullscreenHints, GamepadState, GateAuthInput, GateChrome,
    GateControls, GateFocus, GateGeometry, GateKeyControls, GatePassphraseControls,
    GatePointerControls, GatePowerMenuControls, GatePowerMenuState, GatePowerOption,
    GateRegionControls, GateTriggerControls, GateUserHeader, GlobalNavControls, HeaderItem,
    HeaderLayout, HeaderSlot, HitRegion, InputEvent, InstallerCardControls, InstallerChrome,
    InstallerCommand, InstallerControls, InstallerDetail, InstallerFooter, InstallerGeometry,
    InstallerInputControls, InstallerIssue, InstallerLanguage, InstallerMode, InstallerPhase,
    InstallerPillAction, InstallerPillGeometry, InstallerPillLayout, InstallerPowerAction,
    InstallerPowerModalControls, InstallerProgress, InstallerScene, InstallerStatusBar,
    InstallerStatusPillControls, InstallerStep, InstallerStrings, InstallerTarget,
    InstallerVersion, InstallerView, IntentOverlay, IntentPointerControls, IntentPointerMode,
    KeyCap, KeyCode, KeyHint, KeyStroke, LanguageFocus, LanguageOptionCopy, LanguageStepCopy,
    LeftFlushedSearchTopBar, LeftFlushedStatusTopBar, Modifiers, NavDirection, NavFocus,
    NavFocusHints, OutcomeActions, OutcomeFocus, OverlayGeometry, PillGeometry, PointerControls,
    PowerAction, PowerModalControls, PowerModalCopy, PowerModalGeometry, PowerModalHints,
    PowerModalPointerControls, PowerModalState, PreFlightErrorFocus, RailPeek, RailPointerControls,
    RailView, RealmGateCommand, RealmGateScene, RealmGateStatus, RegionStrip, RegionTab,
    ResizeControls, ResponsiveTopBar, ReviewFieldLabels, ReviewFocus, ReviewPresentation,
    SearchControls, SearchOpenHints, SearchVisibility, SetupChrome, SetupCommand, SetupFields,
    SetupFocus, SetupGeometry, SetupInputControls, SetupStatus, ShortcutPopupControls,
    ShortcutPopupHints, ShortcutPopupState, ShortcutSheet, SizedStageLayout, SlotStageLayout,
    SplitFocusControls, StackedTopBar, StageCardLayout, StageGeometry, StatusPillAction,
    StatusPillControls, StatusTelemetry, StepBadgeState, TaskRailControls, TopBarGeometry,
    TopBarLayout, UiFrame, VerticalDirection, VerticalStep, DEFAULT_RAIL_PEEK_MS,
    INSTALLER_DETAIL_MAX_BYTES, MAX_GAMEPADS, MAX_HEADER_SLOTS, RESIZE_GRIP_SIZE,
};
pub use shape::{
    AntiAliased, Capsule, Difference, Disc, Intersection, Ring, Rotated45, RoundedRectShape, Shape,
    Stroke, Union, UpwardFan, SHAPE_UNIT,
};
pub use surface::{
    ClippedFramebuffer, Color, CountedFramebuffer, DirtyTrackedFramebuffer, DisplayScale, Drawable,
    FakeFramebuffer, Framebuffer, PixelChecksum, Rect, ScaledFramebuffer, SliceFramebuffer,
    SurfaceFault, ViewportFramebuffer,
};
pub use theme::{DesktopTheme, TextScale, ThemeMode, UiScale, VisualPreferences};
pub use ui::{
    AuditedUiTree, BoundedUiTree, CapabilityGatedUiTree, CardUiLayout, FakeMediaSurface,
    FakeUiTreeSource, FrozenUiPage, FrozenUiTree, HeadedUiTree, MediaSurfaceSource,
    ResponsiveSplitLayout, RingUiLog, SoftWrap, SoftWrappedLayout, StatusBarLayout, SurfaceGrant,
    TextLineStyle, UiAuditEvent, UiAuditSink, UiElement, UiFault, UiGeometry, UiLayout, UiLimits,
    UiNode, UiRects, UiText, UiTree, UiTreeSource, ValidatedUiTree, WireUiTreeSource, WrappedSlice,
    MAX_UI_DEPTH, MAX_UI_NODES, MAX_UI_TEXT_BYTES, MAX_UI_TEXT_POOL_BYTES, MAX_UI_WIRE_BYTES,
    UI_TREE_FORMAT_VERSION,
};
