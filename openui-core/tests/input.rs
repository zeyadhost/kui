//! Logical keyboard behavior is independent of the USB controller.
#[allow(dead_code)]
#[path = "../../kernel/src/input.rs"]
mod input;

use input::{
    HidKeymap::{Shell, Tty},
    KeyEvent::*,
};

#[test]
fn both_hosts_decode_navigation_selection_and_shifted_punctuation() {
    for keyboard in [Tty, Shell { caps_lock: false }] {
        for shift in [0x02, 0x20] {
            assert_eq!(keyboard.key(0x4a, shift), Some(SelectHome));
            assert_eq!(keyboard.key(0x4f, shift), Some(SelectRight));
            assert_eq!(keyboard.key(0x1f, shift), Some(Char('@')));
            assert_eq!(keyboard.key(0x31, shift), Some(Char('|')));
        }
        assert_eq!(keyboard.key(0x4a, 0), Some(Home));
        assert_eq!(keyboard.key(0x4f, 0), Some(Right));
        assert_eq!(keyboard.key(0, 0), None);
        assert_eq!(keyboard.key(0xff, 0), None);
    }
}

#[test]
fn tty_and_shell_keep_their_existing_control_and_alt_semantics() {
    let shell = Shell { caps_lock: false };
    for ctrl in [0x01, 0x10] {
        assert_eq!(Tty.key(4, ctrl), Some(SelectAll));
        assert_eq!(shell.key(4, ctrl), Some(SelectAll));
        assert_eq!(Tty.key(6, ctrl), Some(Interrupt));
        assert_eq!(shell.key(6, ctrl), Some(Control(3)));
        assert_eq!(Tty.key(7, ctrl), Some(Eof));
        assert_eq!(shell.key(7, ctrl), Some(Control(4)));
        assert_eq!(Tty.key(0x2c, ctrl), Some(Control(0)));
        assert_eq!(shell.key(0x2c, ctrl), Some(Control(b' ')));
    }
    assert_eq!(Tty.key(4, 0x04), Some(Char('a')));
    assert_eq!(shell.key(4, 0x04), None);
    assert_eq!(Tty.key(0x58, 0), Some(Enter));
    assert_eq!(shell.key(0x58, 0), None);
}
