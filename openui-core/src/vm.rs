use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Sandboxed Ring-0 bytecode VM for AI-emitted KernelModules & SyscallDefs.
/// Executes with strict instruction fuel limits so user/AI modules can never hang or fault the kernel.

#[derive(Debug, Clone, PartialEq)]
pub enum VmError {
    Compile(String),
    FuelExhausted,
    StackUnderflow,
    DivByZero,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HostOp {
    Px,    // px(x, y, color)
    Rect,  // rect(x, y, w, h, color)
    Clear, // clear(color)
    Beep,  // beep(hz, ms)
    Ticks, // ticks() -> i32
    Rand,  // rand() -> i32
    Sin,   // sin(deg) -> -1000..1000
    Cos,   // cos(deg) -> -1000..1000
    Rgb,   // rgb(r, g, b) -> u32
    Hsv,   // hsv(h, s, v) -> u32
    Abs,   // abs(x)
    Min,   // min(a, b)
    Max,   // max(a, b)
    Clamp, // clamp(x, lo, hi)
    MemGet,
    MemSet,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Push(i32),
    Pop,
    LoadLocal(u8),
    StoreLocal(u8),
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Neg,
    Not,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    Jmp(usize),
    JmpIfZero(usize),
    Host(HostOp),
    Ret,
}

pub trait HostCall {
    fn set_pixel(&mut self, x: i32, y: i32, color: u32);
    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32);
    fn clear(&mut self, color: u32);
    fn beep(&mut self, hz: u32, ms: u32);
    fn ticks(&self) -> u32;
}

#[derive(Debug, Clone)]
pub struct VmProgram {
    pub ops: Vec<Op>,
    pub locals: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct KuiVm {
    pub program: VmProgram,
    pub mem: Vec<i32>,
    pub rng_state: u32,
}

impl KuiVm {
    pub fn compile(source: &str) -> Result<Self, VmError> {
        let program = compile_script(source)?;
        Ok(Self {
            program,
            mem: vec![0i32; 2048],
            rng_state: 0x1234_5678,
        })
    }

    pub fn run(&mut self, args: &[( &str, i32 )], host: &mut dyn HostCall, max_fuel: usize) -> Result<i32, VmError> {
        let mut locals = vec![0i32; self.program.locals.len().max(16)];
        for (name, val) in args {
            if let Some(idx) = self.program.locals.iter().position(|n| n == name) {
                locals[idx] = *val;
            }
        }

        let mut stack: Vec<i32> = Vec::with_capacity(64);
        let mut pc: usize = 0;
        let mut fuel = max_fuel;
        let ops = &self.program.ops;

        while pc < ops.len() {
            if fuel == 0 {
                return Err(VmError::FuelExhausted);
            }
            fuel -= 1;

            match ops[pc] {
                Op::Push(v) => stack.push(v),
                Op::Pop => {
                    stack.pop();
                }
                Op::LoadLocal(i) => {
                    stack.push(*locals.get(i as usize).unwrap_or(&0));
                }
                Op::StoreLocal(i) => {
                    let v = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if let Some(slot) = locals.get_mut(i as usize) {
                        *slot = v;
                    }
                }
                Op::Add => bin_op(&mut stack, |a, b| a.wrapping_add(b))?,
                Op::Sub => bin_op(&mut stack, |a, b| a.wrapping_sub(b))?,
                Op::Mul => bin_op(&mut stack, |a, b| a.wrapping_mul(b))?,
                Op::Div => {
                    let b = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let a = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if b == 0 {
                        stack.push(0);
                    } else {
                        stack.push(a.wrapping_div(b));
                    }
                }
                Op::Mod => {
                    let b = stack.pop().ok_or(VmError::StackUnderflow)?;
                    let a = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if b == 0 {
                        stack.push(0);
                    } else {
                        stack.push(a.wrapping_rem(b));
                    }
                }
                Op::BitAnd => bin_op(&mut stack, |a, b| a & b)?,
                Op::BitOr => bin_op(&mut stack, |a, b| a | b)?,
                Op::BitXor => bin_op(&mut stack, |a, b| a ^ b)?,
                Op::Shl => bin_op(&mut stack, |a, b| a.wrapping_shl((b & 31) as u32))?,
                Op::Shr => bin_op(&mut stack, |a, b| a.wrapping_shr((b & 31) as u32))?,
                Op::Neg => {
                    let a = stack.pop().ok_or(VmError::StackUnderflow)?;
                    stack.push(a.wrapping_neg());
                }
                Op::Not => {
                    let a = stack.pop().ok_or(VmError::StackUnderflow)?;
                    stack.push(if a == 0 { 1 } else { 0 });
                }
                Op::Eq => bin_op(&mut stack, |a, b| if a == b { 1 } else { 0 })?,
                Op::Neq => bin_op(&mut stack, |a, b| if a != b { 1 } else { 0 })?,
                Op::Lt => bin_op(&mut stack, |a, b| if a < b { 1 } else { 0 })?,
                Op::Le => bin_op(&mut stack, |a, b| if a <= b { 1 } else { 0 })?,
                Op::Gt => bin_op(&mut stack, |a, b| if a > b { 1 } else { 0 })?,
                Op::Ge => bin_op(&mut stack, |a, b| if a >= b { 1 } else { 0 })?,
                Op::Jmp(target) => {
                    pc = target;
                    continue;
                }
                Op::JmpIfZero(target) => {
                    let cond = stack.pop().ok_or(VmError::StackUnderflow)?;
                    if cond == 0 {
                        pc = target;
                        continue;
                    }
                }
                Op::Host(hop) => match hop {
                    HostOp::Px => {
                        let c = stack.pop().unwrap_or(0) as u32;
                        let y = stack.pop().unwrap_or(0);
                        let x = stack.pop().unwrap_or(0);
                        host.set_pixel(x, y, c);
                        stack.push(0);
                    }
                    HostOp::Rect => {
                        let c = stack.pop().unwrap_or(0) as u32;
                        let h = stack.pop().unwrap_or(0);
                        let w = stack.pop().unwrap_or(0);
                        let y = stack.pop().unwrap_or(0);
                        let x = stack.pop().unwrap_or(0);
                        host.fill_rect(x, y, w, h, c);
                        stack.push(0);
                    }
                    HostOp::Clear => {
                        let c = stack.pop().unwrap_or(0) as u32;
                        host.clear(c);
                        stack.push(0);
                    }
                    HostOp::Beep => {
                        let ms = stack.pop().unwrap_or(100).clamp(10, 2000) as u32;
                        let hz = stack.pop().unwrap_or(440).clamp(40, 8000) as u32;
                        host.beep(hz, ms);
                        stack.push(0);
                    }
                    HostOp::Ticks => {
                        stack.push(host.ticks() as i32);
                    }
                    HostOp::Rand => {
                        // xorshift32
                        let mut x = self.rng_state;
                        x ^= x << 13;
                        x ^= x >> 17;
                        x ^= x << 5;
                        self.rng_state = x;
                        stack.push((x & 0x7FFF_FFFF) as i32);
                    }
                    HostOp::Sin => {
                        let deg = stack.pop().unwrap_or(0);
                        stack.push(fast_sin(deg));
                    }
                    HostOp::Cos => {
                        let deg = stack.pop().unwrap_or(0);
                        stack.push(fast_sin(deg.wrapping_add(90)));
                    }
                    HostOp::Rgb => {
                        let b = stack.pop().unwrap_or(0).clamp(0, 255) as u32;
                        let g = stack.pop().unwrap_or(0).clamp(0, 255) as u32;
                        let r = stack.pop().unwrap_or(0).clamp(0, 255) as u32;
                        stack.push(((r << 16) | (g << 8) | b) as i32);
                    }
                    HostOp::Hsv => {
                        let v = stack.pop().unwrap_or(255).clamp(0, 255) as u32;
                        let s = stack.pop().unwrap_or(255).clamp(0, 255) as u32;
                        let h = stack.pop().unwrap_or(0).rem_euclid(360) as u32;
                        stack.push(hsv_to_rgb(h, s, v) as i32);
                    }
                    HostOp::Abs => {
                        let a = stack.pop().unwrap_or(0);
                        stack.push(a.wrapping_abs());
                    }
                    HostOp::Min => bin_op(&mut stack, |a, b| a.min(b))?,
                    HostOp::Max => bin_op(&mut stack, |a, b| a.max(b))?,
                    HostOp::Clamp => {
                        let hi = stack.pop().unwrap_or(255);
                        let lo = stack.pop().unwrap_or(0);
                        let v = stack.pop().unwrap_or(0);
                        stack.push(v.clamp(lo, hi));
                    }
                    HostOp::MemGet => {
                        let idx = stack.pop().unwrap_or(0).rem_euclid(self.mem.len() as i32) as usize;
                        stack.push(self.mem[idx]);
                    }
                    HostOp::MemSet => {
                        let val = stack.pop().unwrap_or(0);
                        let idx = stack.pop().unwrap_or(0).rem_euclid(self.mem.len() as i32) as usize;
                        self.mem[idx] = val;
                        stack.push(val);
                    }
                },
                Op::Ret => {
                    return Ok(stack.pop().unwrap_or(0));
                }
            }
            pc += 1;
        }

        if let Some(idx) = self.program.locals.iter().position(|n| n == "res") {
            return Ok(locals[idx]);
        }
        Ok(stack.pop().unwrap_or(0))
    }
}

fn bin_op(stack: &mut Vec<i32>, f: impl FnOnce(i32, i32) -> i32) -> Result<(), VmError> {
    let b = stack.pop().ok_or(VmError::StackUnderflow)?;
    let a = stack.pop().ok_or(VmError::StackUnderflow)?;
    stack.push(f(a, b));
    Ok(())
}

/// Fast integer sine: input in degrees, output in -1000..=1000.
pub fn fast_sin(deg: i32) -> i32 {
    let d = deg.rem_euclid(360);
    let rad = (d as f64) * core::f64::consts::PI / 180.0;
    (libm::sin(rad) * 1000.0) as i32
}

pub fn hsv_to_rgb(h: u32, s: u32, v: u32) -> u32 {
    if s == 0 {
        return (v << 16) | (v << 8) | v;
    }
    let region = (h / 60) % 6;
    let rem = (h % 60) * 255 / 60;
    let p = (v * (255 - s)) / 255;
    let q = (v * (255 - ((s * rem) / 255))) / 255;
    let t = (v * (255 - ((s * (255 - rem)) / 255))) / 255;
    let (r, g, b) = match region {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

// ---- Tiny C-like script compiler -> KuiVm Op bytecode ----

#[derive(Debug, Clone, PartialEq)]
enum VTok {
    Ident(String),
    Num(i32),
    If,
    Else,
    While,
    Return,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Eq,
    EqEq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    Bang,
    AndAnd,
    OrOr,
    Eof,
}

fn lex_vm(src: &str) -> Result<Vec<VTok>, VmError> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c.is_ascii_digit() {
            if c == b'0' && i + 1 < b.len() && (b[i + 1] == b'x' || b[i + 1] == b'X') {
                i += 2;
                let s = i;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let val = u32::from_str_radix(&src[s..i], 16)
                    .map_err(|_| VmError::Compile("bad hex".to_string()))?;
                out.push(VTok::Num(val as i32));
                continue;
            }
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let val = src[s..i]
                .parse::<i32>()
                .map_err(|_| VmError::Compile("bad int".to_string()))?;
            out.push(VTok::Num(val));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &src[s..i];
            match w {
                "if" => out.push(VTok::If),
                "else" => out.push(VTok::Else),
                "while" => out.push(VTok::While),
                "return" => out.push(VTok::Return),
                "let" | "var" => {} // optional keyword
                _ => out.push(VTok::Ident(w.to_string())),
            }
            continue;
        }
        if i + 1 < b.len() {
            let pair = match (c, b[i + 1]) {
                (b'=', b'=') => Some(VTok::EqEq),
                (b'!', b'=') => Some(VTok::Neq),
                (b'<', b'=') => Some(VTok::Le),
                (b'>', b'=') => Some(VTok::Ge),
                (b'<', b'<') => Some(VTok::Shl),
                (b'>', b'>') => Some(VTok::Shr),
                (b'&', b'&') => Some(VTok::AndAnd),
                (b'|', b'|') => Some(VTok::OrOr),
                _ => None,
            };
            if let Some(t) = pair {
                out.push(t);
                i += 2;
                continue;
            }
        }
        let tok = match c {
            b'(' => VTok::LParen,
            b')' => VTok::RParen,
            b'{' => VTok::LBrace,
            b'}' => VTok::RBrace,
            b'[' => VTok::LBracket,
            b']' => VTok::RBracket,
            b',' => VTok::Comma,
            b';' => VTok::Semi,
            b'=' => VTok::Eq,
            b'<' => VTok::Lt,
            b'>' => VTok::Gt,
            b'+' => VTok::Plus,
            b'-' => VTok::Minus,
            b'*' => VTok::Star,
            b'/' => VTok::Slash,
            b'%' => VTok::Percent,
            b'&' => VTok::Amp,
            b'|' => VTok::Pipe,
            b'^' => VTok::Caret,
            b'!' => VTok::Bang,
            _ => return Err(VmError::Compile("unexpected char".to_string())),
        };
        out.push(tok);
        i += 1;
    }
    out.push(VTok::Eof);
    Ok(out)
}

struct Compiler {
    toks: Vec<VTok>,
    pos: usize,
    ops: Vec<Op>,
    locals: Vec<String>,
}

impl Compiler {
    fn new(toks: Vec<VTok>) -> Self {
        Self {
            toks,
            pos: 0,
            ops: Vec::new(),
            locals: Vec::new(),
        }
    }

    fn peek(&self) -> &VTok {
        self.toks.get(self.pos).unwrap_or(&VTok::Eof)
    }

    fn peek2(&self) -> &VTok {
        self.toks.get(self.pos + 1).unwrap_or(&VTok::Eof)
    }

    fn adv(&mut self) -> VTok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, t: &VTok) -> Result<(), VmError> {
        if self.peek() == t {
            self.adv();
            Ok(())
        } else {
            Err(VmError::Compile("unexpected token".to_string()))
        }
    }

    fn local_slot(&mut self, name: &str) -> u8 {
        if let Some(idx) = self.locals.iter().position(|n| n == name) {
            return idx as u8;
        }
        let idx = self.locals.len();
        self.locals.push(name.to_string());
        idx as u8
    }

    fn compile_block(&mut self) -> Result<(), VmError> {
        while !matches!(self.peek(), VTok::RBrace | VTok::Eof) {
            self.compile_stmt()?;
        }
        Ok(())
    }

    fn compile_stmt(&mut self) -> Result<(), VmError> {
        match self.peek().clone() {
            VTok::Semi => {
                self.adv();
                Ok(())
            }
            VTok::LBrace => {
                self.adv();
                self.compile_block()?;
                self.expect(&VTok::RBrace)
            }
            VTok::Return => {
                self.adv();
                if matches!(self.peek(), VTok::Semi | VTok::RBrace | VTok::Eof) {
                    self.ops.push(Op::Push(0));
                } else {
                    self.compile_expr()?;
                }
                if matches!(self.peek(), VTok::Semi) {
                    self.adv();
                }
                self.ops.push(Op::Ret);
                Ok(())
            }
            VTok::If => {
                self.adv();
                self.expect(&VTok::LParen)?;
                self.compile_expr()?;
                self.expect(&VTok::RParen)?;
                let jz_idx = self.ops.len();
                self.ops.push(Op::JmpIfZero(0));
                self.compile_stmt()?;
                if matches!(self.peek(), VTok::Else) {
                    self.adv();
                    let jmp_end = self.ops.len();
                    self.ops.push(Op::Jmp(0));
                    let else_start = self.ops.len();
                    self.ops[jz_idx] = Op::JmpIfZero(else_start);
                    self.compile_stmt()?;
                    let end = self.ops.len();
                    self.ops[jmp_end] = Op::Jmp(end);
                } else {
                    let end = self.ops.len();
                    self.ops[jz_idx] = Op::JmpIfZero(end);
                }
                Ok(())
            }
            VTok::While => {
                self.adv();
                let loop_start = self.ops.len();
                self.expect(&VTok::LParen)?;
                self.compile_expr()?;
                self.expect(&VTok::RParen)?;
                let jz_idx = self.ops.len();
                self.ops.push(Op::JmpIfZero(0));
                self.compile_stmt()?;
                self.ops.push(Op::Jmp(loop_start));
                let end = self.ops.len();
                self.ops[jz_idx] = Op::JmpIfZero(end);
                Ok(())
            }
            VTok::Ident(ref name) if matches!(self.peek2(), VTok::Eq) => {
                let name = name.clone();
                self.adv();
                self.adv(); // =
                self.compile_expr()?;
                let slot = self.local_slot(&name);
                self.ops.push(Op::StoreLocal(slot));
                if matches!(self.peek(), VTok::Semi) {
                    self.adv();
                }
                Ok(())
            }
            VTok::Ident(ref name) if name == "mem" && matches!(self.peek2(), VTok::LBracket) => {
                self.adv(); // mem
                self.adv(); // [
                self.compile_expr()?;
                self.expect(&VTok::RBracket)?;
                self.expect(&VTok::Eq)?;
                self.compile_expr()?;
                self.ops.push(Op::Host(HostOp::MemSet));
                self.ops.push(Op::Pop);
                if matches!(self.peek(), VTok::Semi) {
                    self.adv();
                }
                Ok(())
            }
            _ => {
                self.compile_expr()?;
                if matches!(self.peek(), VTok::Semi) {
                    self.adv();
                }
                self.ops.push(Op::Pop);
                Ok(())
            }
        }
    }

    fn compile_expr(&mut self) -> Result<(), VmError> {
        self.compile_or()
    }

    fn compile_or(&mut self) -> Result<(), VmError> {
        self.compile_and()?;
        while matches!(self.peek(), VTok::OrOr) {
            self.adv();
            self.compile_and()?;
            self.ops.push(Op::BitOr);
        }
        Ok(())
    }

    fn compile_and(&mut self) -> Result<(), VmError> {
        self.compile_bit_or()?;
        while matches!(self.peek(), VTok::AndAnd) {
            self.adv();
            self.compile_bit_or()?;
            self.ops.push(Op::BitAnd);
        }
        Ok(())
    }

    fn compile_bit_or(&mut self) -> Result<(), VmError> {
        self.compile_bit_xor()?;
        while matches!(self.peek(), VTok::Pipe) {
            self.adv();
            self.compile_bit_xor()?;
            self.ops.push(Op::BitOr);
        }
        Ok(())
    }

    fn compile_bit_xor(&mut self) -> Result<(), VmError> {
        self.compile_bit_and()?;
        while matches!(self.peek(), VTok::Caret) {
            self.adv();
            self.compile_bit_and()?;
            self.ops.push(Op::BitXor);
        }
        Ok(())
    }

    fn compile_bit_and(&mut self) -> Result<(), VmError> {
        self.compile_eq()?;
        while matches!(self.peek(), VTok::Amp) {
            self.adv();
            self.compile_eq()?;
            self.ops.push(Op::BitAnd);
        }
        Ok(())
    }

    fn compile_eq(&mut self) -> Result<(), VmError> {
        self.compile_cmp()?;
        loop {
            let op = match self.peek() {
                VTok::EqEq => Op::Eq,
                VTok::Neq => Op::Neq,
                _ => break,
            };
            self.adv();
            self.compile_cmp()?;
            self.ops.push(op);
        }
        Ok(())
    }

    fn compile_cmp(&mut self) -> Result<(), VmError> {
        self.compile_shift()?;
        loop {
            let op = match self.peek() {
                VTok::Lt => Op::Lt,
                VTok::Le => Op::Le,
                VTok::Gt => Op::Gt,
                VTok::Ge => Op::Ge,
                _ => break,
            };
            self.adv();
            self.compile_shift()?;
            self.ops.push(op);
        }
        Ok(())
    }

    fn compile_shift(&mut self) -> Result<(), VmError> {
        self.compile_add()?;
        loop {
            let op = match self.peek() {
                VTok::Shl => Op::Shl,
                VTok::Shr => Op::Shr,
                _ => break,
            };
            self.adv();
            self.compile_add()?;
            self.ops.push(op);
        }
        Ok(())
    }

    fn compile_add(&mut self) -> Result<(), VmError> {
        self.compile_mul()?;
        loop {
            let op = match self.peek() {
                VTok::Plus => Op::Add,
                VTok::Minus => Op::Sub,
                _ => break,
            };
            self.adv();
            self.compile_mul()?;
            self.ops.push(op);
        }
        Ok(())
    }

    fn compile_mul(&mut self) -> Result<(), VmError> {
        self.compile_unary()?;
        loop {
            let op = match self.peek() {
                VTok::Star => Op::Mul,
                VTok::Slash => Op::Div,
                VTok::Percent => Op::Mod,
                _ => break,
            };
            self.adv();
            self.compile_unary()?;
            self.ops.push(op);
        }
        Ok(())
    }

    fn compile_unary(&mut self) -> Result<(), VmError> {
        match self.peek() {
            VTok::Minus => {
                self.adv();
                self.compile_unary()?;
                self.ops.push(Op::Neg);
                Ok(())
            }
            VTok::Bang => {
                self.adv();
                self.compile_unary()?;
                self.ops.push(Op::Not);
                Ok(())
            }
            _ => self.compile_primary(),
        }
    }

    fn compile_primary(&mut self) -> Result<(), VmError> {
        match self.adv() {
            VTok::Num(n) => {
                self.ops.push(Op::Push(n));
                Ok(())
            }
            VTok::LParen => {
                self.compile_expr()?;
                self.expect(&VTok::RParen)
            }
            VTok::Ident(name) => {
                if name == "mem" && matches!(self.peek(), VTok::LBracket) {
                    self.adv();
                    self.compile_expr()?;
                    self.expect(&VTok::RBracket)?;
                    self.ops.push(Op::Host(HostOp::MemGet));
                    return Ok(());
                }
                if matches!(self.peek(), VTok::LParen) {
                    self.adv();
                    let mut argc = 0usize;
                    while !matches!(self.peek(), VTok::RParen | VTok::Eof) {
                        self.compile_expr()?;
                        argc += 1;
                        if matches!(self.peek(), VTok::Comma) {
                            self.adv();
                        } else {
                            break;
                        }
                    }
                    self.expect(&VTok::RParen)?;
                    let hop = match name.as_str() {
                        "px" => HostOp::Px,
                        "rect" => HostOp::Rect,
                        "clear" => HostOp::Clear,
                        "beep" => HostOp::Beep,
                        "ticks" => HostOp::Ticks,
                        "rand" => HostOp::Rand,
                        "sin" => HostOp::Sin,
                        "cos" => HostOp::Cos,
                        "rgb" => HostOp::Rgb,
                        "hsv" => HostOp::Hsv,
                        "abs" => HostOp::Abs,
                        "min" => HostOp::Min,
                        "max" => HostOp::Max,
                        "clamp" => HostOp::Clamp,
                        "ret" => {
                            if argc == 0 {
                                self.ops.push(Op::Push(0));
                            }
                            self.ops.push(Op::Ret);
                            return Ok(());
                        }
                        _ => return Err(VmError::Compile("unknown intrinsic".to_string())),
                    };
                    self.ops.push(Op::Host(hop));
                    Ok(())
                } else {
                    let slot = self.local_slot(&name);
                    self.ops.push(Op::LoadLocal(slot));
                    Ok(())
                }
            }
            _ => Err(VmError::Compile("expected expression".to_string())),
        }
    }
}

fn compile_script(source: &str) -> Result<VmProgram, VmError> {
    let toks = lex_vm(source)?;
    let mut c = Compiler::new(toks);
    c.compile_block()?;
    Ok(VmProgram {
        ops: c.ops,
        locals: c.locals,
        source: source.to_string(),
    })
}
