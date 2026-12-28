//! Logical desktop input shared by kernel drivers and host frontends.
//! Physical scancodes, device report formats and raw key queues stay in the drivers.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Char(char),
    Control(u8),
    Backspace,
    Enter,
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Delete,
    SelectLeft,
    SelectRight,
    SelectHome,
    SelectEnd,
    SelectAll,
    Interrupt,
    Eof,
    PageUp,
    PageDown,
    F1,
    F2,
    F3,
    F5,
    Super,
}

#[derive(Debug, Clone, Copy)]
pub struct MouseState {
    pub x: i32,
    pub y: i32,
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}
