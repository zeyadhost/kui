//! Software-only libretro frontend for kui's OpenUI renderer.
extern crate alloc;

mod abi;
mod app;

// Share the painter and single-line editor, without compiling the kernel,
// installing modules, or exposing hardware to the content.
#[allow(dead_code)]
#[path = "../../kernel/src/gfx/mod.rs"]
mod gfx;
#[allow(dead_code)]
#[path = "../../kernel/src/ui/renderer.rs"]
mod renderer;
#[allow(dead_code)]
#[path = "../../kernel/src/ui/text_edit.rs"]
pub(crate) mod text_edit;

mod ui {
    pub(crate) use crate::text_edit;
}
mod os {
    // Uninhabited targets for desktop-only variants of HitKind.
    pub mod files {
        #[derive(Clone, Debug)]
        pub enum Target {}
    }
    pub mod system_inspector {
        #[derive(Clone, Debug)]
        pub enum InspectorTarget {}
    }
}
mod drivers {
    pub mod pcspeaker {
        pub fn play_tone(_: u32, _: u32) {}
    }
    pub mod ps2 {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum KeyEvent {
            Char(char),
            Backspace,
            Delete,
            Left,
            Right,
            Home,
            End,
            SelectLeft,
            SelectRight,
            SelectHome,
            SelectEnd,
            SelectAll,
            Up,
            Down,
            Enter,
            PageUp,
            PageDown,
        }
    }
}
