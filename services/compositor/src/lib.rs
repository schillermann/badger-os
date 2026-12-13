//! # `badger-compositor`
//!
//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap ARGB8888 pixel
//! compositor for the Badger OS Classic PC Intent-First Desktop in strict Elegant Objects style:
//! - **Abstract Pixel Surface & Decorators** ([`Framebuffer`], [`Drawable`], [`PixelChecksum`],
//!   [`SliceFramebuffer`], [`FkFramebuffer`], [`ClippedFramebuffer`],
//!   [`DirtyTrackingFramebuffer`], [`CountedFramebuffer`]).
//! - **Calm Light & Calm Dark Themes** ([`DesktopTheme`], [`ThemeMode`]).
//! - **Pure `no_std` 5×7 Bitmap Font & 2D [`Drawable`] Primitives** ([`BitmapFont`],
//!   [`DiagonalGradient`], [`RoundedBox`], [`RoundedOutline`], [`FilledDisc`], [`ProgressDots`]).
//! - **Composable `RenderLayer` Decorator Stack** ([`GradientCanvasLayer`],
//!   [`WorkspaceCardsLayer`], [`UiTreeLayer`], [`StatusRailLayer`], [`PeekingRailLayer`],
//!   [`StatusPillLayer`], [`IntentOverlayLayer`], [`CommandBarLayer`], [`PowerModalLayer`], and
//!   [`DesktopCompositor`] facade) split into cohesive submodules.
//! - **Cohesive Scene & Controls Decorators** ([`DesktopScene`] with ≤ 5 attributes,
//!   [`IntentOverlayState`], [`ChromeState`], [`StatusTelemetry`], [`RailViewState`],
//!   [`DesktopControls`], [`StandardControls`], [`PowerModalControls`], [`PointerControls`]).
//! - **ADR-001 Declarative UI Trees + capability-gated `MediaSurface`** ([`UiTree`],
//!   [`UiTreeSource`], [`BoundedUiTree`], [`CapabilityGatedUiTree`], [`AuditedUiTree`],
//!   [`FrozenUiTree`], [`HeadedUiTree`], [`UiLayout`], [`UiFrame`], [`CardBody`]).

#![no_std]
#![forbid(unsafe_code)]

pub mod font;
pub mod layer;
pub mod scene;
pub mod surface;
pub mod theme;
pub mod ui;

pub use font::{
    BitmapFont, DiagonalGradient, FilledDisc, ProgressDots, RoundedBox, RoundedOutline,
    GLYPH_ADVANCE, GLYPH_HEIGHT, GLYPH_WIDTH,
};
pub use layer::{
    CardBody, CommandBarLayer, DesktopCompositor, GateCanvasLayer, GateCardLayer, GateLayer,
    GatePowerLayer, GateRenderReport, GradientCanvasLayer, IntentOverlayLayer, PeekingRailLayer,
    PowerModalLayer, RealmGateCompositor, RenderLayer, RenderReport, SearchBarLayer,
    StatusPillLayer, StatusRailLayer, UiTreeLayer, WorkspaceCardsLayer,
};
pub use scene::{
    AppControls, ChromeState, ClampedListNav, DesktopCommand, DesktopControls,
    DesktopLayoutMetrics, DesktopScene, FullscreenAwareNav, GateChrome, GateControls, GateFocus,
    GateGeometry, GatePassphraseControls, GatePointerControls, GatePowerMenuControls,
    GatePowerMenuState, GatePowerOption, GateRegionControls, GateTriggerControls,
    GlobalNavControls, HitRegion, InputEvent, IntentOverlayState, LeftFlushedSearchTopBar,
    LeftFlushedStatusTopBar, NavDirection, NavFocus, NavState, NavStep, NullControls,
    NullGateControls, OverlayGeometry, PillGeometry, PointerControls, PowerAction,
    PowerModalControls, PowerModalState, RailAwareNav, RailPeek, RailViewState, RealmGateCommand,
    RealmGateScene, RealmGateStatus, RegionRingNav, ResizeControls, ResponsiveTopBar,
    SearchControls, SearchVisibility, SizedStageLayout, SlotStageLayout, SplitAwareNav,
    StackedTopBar, StageCardLayout, StageGeometry, StandardControls, StandardGateControls,
    StatusPillAction, StatusPillControls, StatusTelemetry, TaskRailControls, TopBarGeometry,
    TopBarLayout, UiFrame, VerticalDirection, VerticalStep, WrappingListNav, DEFAULT_RAIL_PEEK_MS,
    RESIZE_GRIP_SIZE,
};
pub use surface::{
    ClippedFramebuffer, Color, CountedFramebuffer, DirtyTrackingFramebuffer, Drawable,
    FkFramebuffer, Framebuffer, PixelChecksum, Rect, SliceFramebuffer, SurfaceFault,
};
pub use theme::{DesktopTheme, ThemeMode};
pub use ui::{
    AuditedUiTree, BoundedUiTree, CapabilityGatedUiTree, FkMediaSurface, FkUiTreeSource,
    FrozenUiPage, FrozenUiTree, HeadedUiTree, MediaSurfaceSource, RingUiLog, SurfaceGrant,
    UiAuditEvent, UiAuditSink, UiElement, UiFault, UiLayout, UiLimits, UiNode, UiRects, UiText,
    UiTree, UiTreeSource, WireUiTreeSource, MAX_UI_DEPTH, MAX_UI_NODES, MAX_UI_TEXT_BYTES,
    MAX_UI_WIRE_BYTES, UI_TREE_FORMAT_VERSION,
};
