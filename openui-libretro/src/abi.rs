//! libretro.h API v1. Callback pointers belong to the frontend. Do not hold
//! locks across callbacks (input_poll can synchronously deliver keyboard events).
use crate::{app::App, drivers::ps2::KeyEvent as Key};
use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;

pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 480;
const GET_SYSTEM_DIRECTORY: u32 = 9;
const SET_PIXEL_FORMAT: u32 = 10;
const XRGB8888: u32 = 1;
const SET_KEYBOARD_CALLBACK: u32 = 12;
const JOYPAD: u32 = 1;
const KEYBOARD: u32 = 3;

#[repr(C)]
pub struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

#[repr(C)]
pub struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

#[repr(C)]
pub struct AvInfo {
    base_width: u32,
    base_height: u32,
    max_width: u32,
    max_height: u32,
    aspect_ratio: f32,
    fps: f64,
    sample_rate: f64,
}

type Environment = extern "C" fn(u32, *mut c_void) -> bool;
type Video = extern "C" fn(*const c_void, u32, u32, usize);
type Sample = extern "C" fn(i16, i16);
type Batch = extern "C" fn(*const i16, usize) -> usize;
type Poll = extern "C" fn();
type State = extern "C" fn(u32, u32, u32, u32) -> i16;

#[derive(Default, Clone, Copy)]
struct Callbacks {
    environment: Option<Environment>,
    video: Option<Video>,
    sample: Option<Sample>,
    batch: Option<Batch>,
    poll: Option<Poll>,
    state: Option<State>,
}

static CALLBACKS: Mutex<Callbacks> = Mutex::new(Callbacks {
    environment: None,
    video: None,
    sample: None,
    batch: None,
    poll: None,
    state: None,
});
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static KEYS: Mutex<Vec<Key>> = Mutex::new(Vec::new());

struct Session {
    app: App,
    previous: [bool; 512],
    keyboard: bool,
}

macro_rules! setter {
    ($name:ident, $field:ident, $ty:ty) => {
        #[no_mangle]
        pub extern "C" fn $name(cb: Option<$ty>) {
            CALLBACKS.lock().unwrap().$field = cb;
        }
    };
}
setter!(retro_set_environment, environment, Environment);
setter!(retro_set_video_refresh, video, Video);
setter!(retro_set_audio_sample, sample, Sample);
setter!(retro_set_audio_sample_batch, batch, Batch);
setter!(retro_set_input_poll, poll, Poll);
setter!(retro_set_input_state, state, State);

#[no_mangle]
pub extern "C" fn retro_api_version() -> u32 {
    1
}

#[no_mangle]
pub extern "C" fn retro_init() {
    // The desktop receives this module from Limine. A frontend may instead
    // provide it in its system directory. Keep one allocation across resets.
    static ICONS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let Some(env) = CALLBACKS.lock().unwrap().environment else {
        return;
    };
    let mut dir: *const c_char = std::ptr::null();
    unsafe {
        if !env(GET_SYSTEM_DIRECTORY, (&raw mut dir).cast()) || dir.is_null() {
            return;
        }
        if let Ok(path) = CStr::from_ptr(dir).to_str() {
            if let Ok(bytes) = std::fs::read(std::path::Path::new(path).join("se98.rgba")) {
                crate::gfx::icons::load_compact_pack(ICONS.get_or_init(|| bytes));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn retro_deinit() {
    retro_unload_game();
    *CALLBACKS.lock().unwrap() = Callbacks::default();
}

#[no_mangle]
pub unsafe extern "C" fn retro_get_system_info(info: *mut SystemInfo) {
    if !info.is_null() {
        info.write(SystemInfo {
            library_name: c"OpenUI".as_ptr(),
            library_version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast(),
            valid_extensions: c"oui".as_ptr(),
            need_fullpath: true,
            block_extract: false,
        });
    }
}

#[no_mangle]
pub unsafe extern "C" fn retro_get_system_av_info(info: *mut AvInfo) {
    if !info.is_null() {
        info.write(AvInfo {
            base_width: WIDTH as u32,
            base_height: HEIGHT as u32,
            max_width: WIDTH as u32,
            max_height: HEIGHT as u32,
            aspect_ratio: 4.0 / 3.0,
            fps: 60.0,
            sample_rate: 48000.0,
        });
    }
}

#[repr(C)]
struct Keyboard {
    callback: extern "C" fn(bool, u32, u32, u16),
}

#[no_mangle]
pub unsafe extern "C" fn retro_load_game(game: *const GameInfo) -> bool {
    retro_unload_game();
    let Some(game) = game.as_ref() else {
        return false;
    };
    if game.path.is_null() {
        return false;
    }
    let Ok(path) = CStr::from_ptr(game.path).to_str() else {
        return false;
    };
    let Some(env) = CALLBACKS.lock().unwrap().environment else {
        return false;
    };
    let mut format = XRGB8888;
    if !env(SET_PIXEL_FORMAT, (&raw mut format).cast()) {
        return false;
    }
    let Ok(Some(app)) = std::panic::catch_unwind(|| App::load(path)) else {
        return false;
    };
    let mut callback = Keyboard {
        callback: keyboard_event,
    };
    let keyboard = env(SET_KEYBOARD_CALLBACK, (&raw mut callback).cast());
    *SESSION.lock().unwrap() = Some(Session {
        app,
        previous: [false; 512],
        keyboard,
    });
    true
}

#[no_mangle]
pub extern "C" fn retro_unload_game() {
    SESSION.lock().unwrap().take();
    KEYS.lock().unwrap().clear();
}

#[no_mangle]
pub extern "C" fn retro_reset() {
    KEYS.lock().unwrap().clear();
    let Some(mut session) = SESSION.lock().unwrap().take() else {
        return;
    };
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.app.reset())).is_ok() {
        *SESSION.lock().unwrap() = Some(session);
    }
}

fn key(code: u32, character: u32, modifiers: u16) -> Option<Key> {
    use Key::*;
    let shift = modifiers & 1 != 0;
    Some(match code {
        8 => Backspace,
        9 if shift => Up,
        9 | 274 => Down,
        13 | 271 => Enter,
        97 if modifiers & 2 != 0 => SelectAll,
        127 => Delete,
        273 => Up,
        275 if shift => SelectRight,
        275 => Right,
        276 if shift => SelectLeft,
        276 => Left,
        278 if shift => SelectHome,
        278 => Home,
        279 if shift => SelectEnd,
        279 => End,
        280 => PageUp,
        281 => PageDown,
        _ => Char(char::from_u32(character).filter(|c| !c.is_control())?),
    })
}

extern "C" fn keyboard_event(down: bool, code: u32, character: u32, modifiers: u16) {
    if down {
        if let Some(event) = key(code, character, modifiers) {
            let mut queue = KEYS.lock().unwrap();
            if queue.len() < 256 {
                queue.push(event);
            }
        }
    }
}

impl Session {
    fn poll(&mut self, state: State, events: &mut Vec<Key>) {
        use Key::*;
        // One action per press, even if the frontend holds a button for many frames.
        let pad_start = events.len();
        for (id, event) in [
            (4, Up),
            (5, Down),
            (6, Left),
            (7, Right),
            (8, Enter),
            (10, PageUp),
            (11, PageDown),
        ] {
            let down = state(0, JOYPAD, 0, id) != 0;
            // A keyboard arrow may also be mapped to the RetroPad.
            if down && !self.previous[id as usize] && !events[..pad_start].contains(&event) {
                events.push(event);
            }
            self.previous[id as usize] = down;
        }
        if !self.keyboard {
            // Frontends without text events expose physical RETROK positions only.
            let shift = state(0, KEYBOARD, 0, 303) != 0 || state(0, KEYBOARD, 0, 304) != 0;
            for code in (32..=126).chain([8, 9, 13, 127, 273, 274, 275, 276, 278, 279, 280, 281]) {
                let down = state(0, KEYBOARD, 0, code) != 0;
                let old = &mut self.previous[16 + code as usize];
                if down && !*old {
                    let c = if shift {
                        (code as u8).to_ascii_uppercase() as u32
                    } else {
                        code
                    };
                    if let Some(k) = key(code, c, shift as u16) {
                        if !events.contains(&k) {
                            events.push(k);
                        }
                    }
                }
                *old = down;
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn retro_run() {
    let cb = *CALLBACKS.lock().unwrap();
    if let Some(poll) = cb.poll {
        poll();
    }
    let Some(mut session) = SESSION.lock().unwrap().take() else {
        return;
    };
    let mut events = std::mem::take(&mut *KEYS.lock().unwrap());
    if let Some(state) = cb.state {
        session.poll(state, &mut events);
    }
    // Contain Rust panics at the ABI boundary, dropping the failed session.
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for event in events {
            session.app.input(event);
        }
    }))
    .is_err()
    {
        return;
    }
    if let Some(video) = cb.video {
        video(
            session.app.pixels.as_ptr().cast(),
            WIDTH as u32,
            HEIGHT as u32,
            WIDTH * 4,
        );
    }
    // Silence keeps audio-paced frontends advancing at 60 Hz.
    if let Some(batch) = cb.batch {
        batch([0i16; 1600].as_ptr(), 800);
    } else if let Some(sample) = cb.sample {
        for _ in 0..800 {
            sample(0, 0);
        }
    }
    *SESSION.lock().unwrap() = Some(session);
}

// Required entry points for unsupported optional libretro features.
#[no_mangle]
pub extern "C" fn retro_set_controller_port_device(_: u32, _: u32) {}
#[no_mangle]
pub extern "C" fn retro_get_region() -> u32 {
    0
}
#[no_mangle]
pub extern "C" fn retro_serialize_size() -> usize {
    0
}
#[no_mangle]
pub extern "C" fn retro_serialize(_: *mut c_void, _: usize) -> bool {
    false
}
#[no_mangle]
pub extern "C" fn retro_unserialize(_: *const c_void, _: usize) -> bool {
    false
}
#[no_mangle]
pub extern "C" fn retro_cheat_reset() {}
#[no_mangle]
pub extern "C" fn retro_cheat_set(_: u32, _: bool, _: *const c_char) {}
#[no_mangle]
pub extern "C" fn retro_load_game_special(_: u32, _: *const GameInfo, _: usize) -> bool {
    false
}
#[no_mangle]
pub extern "C" fn retro_get_memory_data(_: u32) -> *mut c_void {
    std::ptr::null_mut()
}
#[no_mangle]
pub extern "C" fn retro_get_memory_size(_: u32) -> usize {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn held(_: u32, device: u32, _: u32, id: u32) -> i16 {
        i16::from(device == KEYBOARD && matches!(id, 97 | 304))
    }

    #[test]
    fn polled_keyboard_fallback_emits_one_uppercase_character_per_press() {
        let mut session = Session {
            app: App::default(),
            previous: [false; 512],
            keyboard: false,
        };
        let mut events = Vec::new();
        session.poll(held, &mut events);
        session.poll(held, &mut events);
        assert!(matches!(events.as_slice(), [Key::Char('A')]));
    }
}
