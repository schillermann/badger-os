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

#![no_std]
#![forbid(unsafe_code)]

pub mod font;
pub mod layer;
pub mod scene;
pub mod surface;
pub mod theme;

pub use font::{
    draw_progress_dots, fill_circle, fill_diagonal_gradient, fill_rounded_rect,
    stroke_rounded_rect, BitmapFont, GLYPH_ADVANCE, GLYPH_HEIGHT, GLYPH_WIDTH,
};
pub use layer::{
    CommandBarLayer, DesktopCompositor, GradientCanvasLayer, IntentOverlayLayer, RenderLayer,
    RenderReport, StatusPillLayer, StatusRailLayer, WorkspaceCardsLayer,
};
pub use scene::{
    DesktopLayoutMetrics, DesktopScene, HitRegion, InputEvent, NavFocus, StatusPillData,
};
pub use surface::{
    fnv1a_pixels, ClippedFramebuffer, Color, CountedFramebuffer, DirtyTrackingFramebuffer,
    FkFramebuffer, Framebuffer, Rect, SliceFramebuffer, SurfaceFault,
};
pub use theme::{DesktopTheme, ThemeMode};
