//! Centered OLED modal overlays (`MenuModal`, `HelpModal`, `AboutModal`) built on the shared
//! [`badger_compositor`] modal chrome (`ModalCard`, `ModalMetrics`, `ModalTitle`).

mod about;
mod guide;
mod menu;

use badger_compositor::{Drawable, Framebuffer};
pub(crate) use badger_compositor::{ModalCard, ModalMetrics, ModalTitle};

use crate::layout::ConsoleLayout;
use crate::session::{ConsoleModal, ConsoleSession};

use about::AboutModal;
use guide::HelpModal;
use menu::MenuModal;

/// Active modal overlay dispatcher (single point of dispatch shared by full and dirty renders).
pub(crate) struct ModalOverlay<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> ModalOverlay<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }
}

impl Drawable for ModalOverlay<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        match self.session.modal() {
            ConsoleModal::None => {}
            ConsoleModal::Menu { selected } => {
                MenuModal::new(self.session, selected, self.layout).draw(fb);
            }
            ConsoleModal::Controls { return_to_menu } => {
                HelpModal::new(self.session, return_to_menu, self.layout).draw(fb);
            }
            ConsoleModal::About => {
                AboutModal::new(self.session, self.layout).draw(fb);
            }
        }
    }
}
