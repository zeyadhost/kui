//! The model can propose these operations. The desktop owns confirmation and execution.

use alloc::string::String;

use crate::parser::{parse_bounded_statement, starts_root_call};
use crate::Expr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemChange {
    Timer(u32),
    Cable(bool),
}

impl SystemChange {
    pub fn starts(line: &str) -> bool {
        starts_root_call(line, &["SystemChange"])
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'));
        let line = lines.next().ok_or("Missing system change")?;
        if !Self::starts(line) || lines.next().is_some() {
            return Err("Use one SystemChange statement".into());
        }
        let Expr::Call { args, .. } = parse_bounded_statement(line)?.expr else {
            return Err("Expected SystemChange".into());
        };
        match args.as_slice() {
            [Expr::Str(action), Expr::Num(rate)]
                if action == "timer" && (*rate == 100.0 || *rate == 250.0) =>
            {
                Ok(Self::Timer(*rate as u32))
            }
            [Expr::Str(action), Expr::Bool(up)] if action == "cable" => Ok(Self::Cable(*up)),
            _ => Err("Choose a 100 or 250 Hz timer, or change the virtual cable state".into()),
        }
    }
}
