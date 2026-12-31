//! Pure `#![no_std]`, zero-heap TV console pixel compositor composing [`HomeScreen`],
//! [`GameViewport`], and [`ModalOverlay`] onto any hardware-blind [`Framebuffer`].

mod circus_screensaver;
mod dj_screensaver;
mod home;
mod kirmes_screensaver;
mod label;
mod miami_screensaver;
mod midnight_screensaver;
mod overlay;
mod palette;
mod screensaver;
mod surface;
mod tokyo_screensaver;
mod ukulele_screensaver;
mod viewport;

use badger_compositor::{Drawable, Framebuffer};

use crate::layout::ConsoleLayout;
use crate::session::{ConsoleModal, ConsoleMode, ConsoleSession, RenderDirty};

use home::{GameTile, HomeScreen, SelectedGameBanner};
use overlay::ModalOverlay;
use palette::BG_BLACK;
use screensaver::ScreensaverScreen;
use viewport::GameViewport;

/// Stateless Badger Arcade TV desktop compositor operating on `&mut dyn Framebuffer`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConsoleCompositor;

impl ConsoleCompositor {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Renders the complete current [`ConsoleSession`] frame (the retro disco & fireworks
    /// screensaver when idle, or the black-background tile launcher / active fullscreen game plus
    /// any active modal overlay) into `fb`.
    pub fn render<F: Framebuffer + ?Sized>(&self, session: &ConsoleSession, fb: &mut F) {
        let mut fb_ref = fb;
        if session.is_screensaver_active() {
            ScreensaverScreen::new(session.screensaver()).draw(&mut fb_ref);
            return;
        }
        let layout = ConsoleLayout::for_screen(fb_ref.width(), fb_ref.height());

        match session.mode() {
            ConsoleMode::Launcher => HomeScreen::new(session, layout).draw(&mut fb_ref),
            ConsoleMode::Playing(_) => GameViewport::new(session, layout).draw(&mut fb_ref),
        }

        ModalOverlay::new(session, layout).draw(&mut fb_ref);
    }

    /// Renders only the damaged [`RenderDirty`] region of `session` into `fb`, avoiding full-screen
    /// repaints on 1 Hz modal ticks, in-tile slideshow advances, or modal interactions.
    pub fn render_dirty<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        dirty: RenderDirty,
        fb: &mut F,
    ) {
        if dirty == RenderDirty::None {
            return;
        }
        let mut fb_ref = fb;
        if session.is_screensaver_active() {
            ScreensaverScreen::new(session.screensaver()).draw(&mut fb_ref);
            return;
        }
        let layout = ConsoleLayout::for_screen(fb_ref.width(), fb_ref.height());

        match dirty {
            RenderDirty::None => {}
            RenderDirty::Full => self.render(session, fb_ref),
            RenderDirty::SelectedTile if session.mode() == ConsoleMode::Launcher => {
                GameTile::new(session, layout, session.selected_index()).draw(&mut fb_ref);
            }
            RenderDirty::LauncherSelection { prev, next }
                if session.mode() == ConsoleMode::Launcher =>
            {
                GameTile::new(session, layout, prev).draw(&mut fb_ref);
                if next != prev {
                    GameTile::new(session, layout, next).draw(&mut fb_ref);
                }
                fb_ref.fill_rect(layout.info_band(), BG_BLACK);
                SelectedGameBanner::new(session, layout).draw(&mut fb_ref);
            }
            RenderDirty::Modal if session.modal() != ConsoleModal::None => {
                ModalOverlay::new(session, layout).draw(&mut fb_ref);
            }
            _ => self.render(session, fb_ref),
        }
    }
}
