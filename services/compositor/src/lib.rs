//! # `badger-compositor`
//!
//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap ARGB8888 pixel
//! compositor for the Badger OS Classic PC Intent-First Desktop in Elegant Objects style:
//! - **Abstract Pixel Surface & Decorators** ([`Framebuffer`], [`SliceFramebuffer`],
//!   [`FkFramebuffer`], [`ClippedFramebuffer`], [`DirtyTrackingFramebuffer`],
//!   [`CountedFramebuffer`]).
//! - **Calm Light & Calm Dark Themes** ([`DesktopTheme`], [`ThemeMode`]).
//! - **Pure `no_std` 5×7 Bitmap Font & 2D Primitives** ([`BitmapFont`], `fill_diagonal_gradient`,
//!   `fill_rounded_rect`, `stroke_rounded_rect`, `draw_progress_dots`).
//! - **Composable `RenderLayer` Decorator Stack** ([`GradientCanvasLayer`],
//!   [`WorkspaceCardsLayer`], [`StatusRailLayer`], [`StatusPillLayer`],
//!   [`IntentOverlayLayer`], [`CommandBarLayer`], and [`DesktopCompositor`] facade) reusing
//!   `badger-workspace` and `badger-intent` completely unchanged.
//! - **ADR-001 Declarative UI Trees + capability-gated `MediaSurface`** ([`UiTree`],
//!   [`UiTreeSource`], [`BoundedUiTree`], [`CapabilityGatedUiTree`], [`AuditedUiTree`],
//!   [`FrozenUiTree`], [`HeadedUiTree`], [`UiLayout`], [`UiFrame`], [`CardBody`], and
//!   [`UiTreeLayer`]): apps publish semantic trees, never pixels.

#![no_std]
#![forbid(unsafe_code)]

pub mod font;
pub mod layer;
pub mod scene;
pub mod surface;
pub mod theme;
pub mod ui;

pub use font::{
    draw_progress_dots, fill_circle, fill_diagonal_gradient, fill_rounded_rect,
    stroke_rounded_rect, BitmapFont, GLYPH_ADVANCE, GLYPH_HEIGHT, GLYPH_WIDTH,
};
pub use layer::{
    CardBody, CommandBarLayer, DesktopCompositor, GradientCanvasLayer, IntentOverlayLayer,
    PeekingRailLayer, PowerModalLayer, RenderLayer, RenderReport, StatusPillLayer, StatusRailLayer,
    UiTreeLayer, WorkspaceCardsLayer,
};
pub use scene::{
    AppInputRouter, ClampedListNav, DesktopCommand, DesktopInputRouter, DesktopLayoutMetrics,
    DesktopScene, GlobalNavRouter, HitRegion, InputEvent, InputRouter, NavDirection, NavFocus,
    NavState, NavStep, NullInputRouter, PointerInputRouter, PowerAction, PowerModalInputRouter,
    PowerModalState, RailAwareNav, RailPeek, RegionRingNav, SearchInputRouter, SearchVisibility,
    SplitAwareNav, StatusPillData, TaskRailInputRouter, UiFrame, VerticalDirection, VerticalStep,
    WrappingListNav, DEFAULT_RAIL_PEEK_MS,
};
pub use surface::{
    fnv1a_pixels, ClippedFramebuffer, Color, CountedFramebuffer, DirtyTrackingFramebuffer,
    FkFramebuffer, Framebuffer, Rect, SliceFramebuffer, SurfaceFault,
};
pub use theme::{DesktopTheme, ThemeMode};
pub use ui::{
    AuditedUiTree, BoundedUiTree, CapabilityGatedUiTree, FkMediaSurface, FkUiTreeSource,
    FrozenUiPage, FrozenUiTree, HeadedUiTree, MediaSurfaceSource, RingUiLog, SurfaceGrant,
    UiAuditEvent, UiAuditSink, UiElement, UiFault, UiLayout, UiLimits, UiNode, UiRects, UiText,
    UiTree, UiTreeSource, WireUiTreeSource, MAX_UI_DEPTH, MAX_UI_NODES, MAX_UI_TEXT_BYTES,
    MAX_UI_WIRE_BYTES, UI_TREE_FORMAT_VERSION,
};
