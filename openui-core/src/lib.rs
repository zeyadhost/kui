#![no_std]

extern crate alloc;

pub mod ast;
mod contracts;
pub mod functions;
pub mod diagnostic;
pub use diagnostic::{Diagnostic, ErrorCode};
pub mod approval;
pub mod apps;
pub mod desktop_setup;
pub mod system_change;
pub mod eval;
pub mod message;
pub mod tools;
pub mod parser;
pub mod themes;
pub mod value;
pub mod viewer;
pub mod vm;
pub mod widgets;
pub mod wat;

pub use ast::{ActionExpr, BinaryOp, Expr, Program, Statement, UnaryOp};
pub use eval::{EvalResult, KernelHost, KernelMutation, Runtime, UiNode};
pub use parser::StreamingParser;
pub use value::Value;
pub use vm::{HostCall, KuiVm, VmError, VmProgram};
