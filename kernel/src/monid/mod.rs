// SPDX-License-Identifier: MIT
//! The lab owns the first reservation before /tmp exists. home::init
//! materializes it for /bin/monid before any userspace program can run.
pub mod receipt;
use core::sync::atomic::{AtomicBool, Ordering};
use receipt::Receipt;

static RESERVED: AtomicBool = AtomicBool::new(false);
static RESULT: spin::Once<Receipt> = spin::Once::new();
pub const PENDING: &str = "Monid: pending /github/releases, quoted $0.000150";

pub fn enabled() -> bool {
    crate::wifi_lab()
        && crate::boot_argument(b"wifi-monid=prompt")
        && !crate::boot_argument(b"wifi-gateway=pair")
        && !crate::boot_argument(b"intel-wifi=desktop")
}

pub fn reserve() -> bool {
    !RESERVED.swap(true, Ordering::SeqCst)
}
pub fn reserved() -> bool {
    RESERVED.load(Ordering::SeqCst)
}
pub fn publish(r: Receipt) {
    RESULT.call_once(|| r);
}
pub fn receipt() -> Receipt {
    RESULT.get().copied().unwrap_or(Receipt::Saved)
}

// During this synchronous call the desktop does not yet own the framebuffer.
pub fn pending(fb: &mut crate::gfx::Framebuffer) {
    use crate::gfx::{
        controls::{ControlInput, ControlStyle},
        win95::ChromeStyle,
        Rect,
    };
    use crate::ui::renderer::{render_node, RenderCtx};
    use openui_core::{KernelHost, Runtime, StreamingParser, Value};
    struct Preview;
    impl KernelHost for Preview {
        fn query(&mut self, _: &str, _: &Value) -> Option<Value> {
            None
        }
        fn syscall(&mut self, _: &str, _: &Value) -> Value {
            Value::Null
        }
    }
    let mut parser = StreamingParser::new();
    let result = parser.push_chunk(r#"root = Card([Header("Monid / Pending", "litescrape /github/releases"),Row([Stat("Quoted USD", "$0.000150"),Stat("Actual USD","Pending")])])"#)
        .and_then(|_| parser.finish())
        .and_then(|_| Runtime::new().evaluate(&parser.program, &mut Preview));
    let root = match result {
        Ok(view) => match view.root {
            Some(root) => root,
            None => {
                crate::serial_println!("Monid: no-root in pending view");
                return;
            }
        },
        Err(error) => {
            crate::serial_println!("Monid: pending view {error}");
            return;
        }
    };
    let rect = Rect::new((fb.width - 480) / 2, (fb.height - 160) / 2, 480, 160);
    let controls = ControlStyle::new(ChromeStyle::Classic, Default::default());
    fb.fill_rect(rect.x, rect.y, rect.w, rect.h, controls.palette.face);
    let mut ctx = RenderCtx {
        fb,
        controls,
        input: ControlInput {
            pointer: None,
            press: None,
            down: false,
            focus: None,
        },
        mouse_x: -1,
        mouse_y: -1,
        hits: &mut Default::default(),
        modules: None,
        active_tabs: &Default::default(),
        ticks: 0,
        window_id: 0,
        focused_text: None,
    };
    render_node(&mut ctx, &root, rect);
    fb.present();
}
