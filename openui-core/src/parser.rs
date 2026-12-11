use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::{ActionExpr, BinaryOp, Expr, Program, Statement, UnaryOp};

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Var(String),
    AtIdent(String),
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Question,
    Eq,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    AndAnd,
    OrOr,
    Eof,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comments
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Strings
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                    match bytes[i] {
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'\\' => s.push('\\'),
                        b'"' => s.push('"'),
                        b'\'' => s.push('\''),
                        other => s.push(other as char),
                    }
                    i += 1;
                } else if c == quote {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    // Preserve UTF-8 characters cleanly
                    if let Some(ch) = input[i..].chars().next() {
                        s.push(ch);
                        i += ch.len_utf8();
                    } else {
                        i += 1;
                    }
                }
            }
            if !closed {
                return Err("unterminated string".to_string());
            }
            tokens.push(Token::Str(s));
            continue;
        }

        // Numbers (including 0x hex)
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0' && i + 1 < bytes.len() && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                let hex_start = i;
                while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let hex_str = &input[hex_start..i];
                let val = i64::from_str_radix(hex_str, 16)
                    .map_err(|_| "invalid hex literal".to_string())?;
                tokens.push(Token::Num(val as f64));
                continue;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let num_str = &input[start..i];
            let val = num_str
                .parse::<f64>()
                .map_err(|_| "invalid number".to_string())?;
            tokens.push(Token::Num(val));
            continue;
        }

        // $variable
        if b == b'$' {
            i += 1;
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i == start {
                return Err("expected variable name after $".to_string());
            }
            tokens.push(Token::Var(input[start..i].to_string()));
            continue;
        }

        // @Action
        if b == b'@' {
            i += 1;
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i == start {
                return Err("expected action name after @".to_string());
            }
            tokens.push(Token::AtIdent(input[start..i].to_string()));
            continue;
        }

        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &input[start..i];
            match word {
                "true" => tokens.push(Token::Bool(true)),
                "false" => tokens.push(Token::Bool(false)),
                "null" => tokens.push(Token::Null),
                _ => tokens.push(Token::Ident(word.to_string())),
            }
            continue;
        }

        // Two-char punctuation
        if i + 1 < bytes.len() {
            match (b, bytes[i + 1]) {
                (b'=', b'=') => {
                    tokens.push(Token::EqEq);
                    i += 2;
                    continue;
                }
                (b'!', b'=') => {
                    tokens.push(Token::NotEq);
                    i += 2;
                    continue;
                }
                (b'<', b'=') => {
                    tokens.push(Token::Le);
                    i += 2;
                    continue;
                }
                (b'>', b'=') => {
                    tokens.push(Token::Ge);
                    i += 2;
                    continue;
                }
                (b'&', b'&') => {
                    tokens.push(Token::AndAnd);
                    i += 2;
                    continue;
                }
                (b'|', b'|') => {
                    tokens.push(Token::OrOr);
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }

        // Single-char punctuation
        let tok = match b {
            b'(' => Token::LParen,
            b')' => Token::RParen,
            b'[' => Token::LBracket,
            b']' => Token::RBracket,
            b'{' => Token::LBrace,
            b'}' => Token::RBrace,
            b',' => Token::Comma,
            b':' => Token::Colon,
            b'.' => Token::Dot,
            b'?' => Token::Question,
            b'=' => Token::Eq,
            b'<' => Token::Lt,
            b'>' => Token::Gt,
            b'+' => Token::Plus,
            b'-' => Token::Minus,
            b'*' => Token::Star,
            b'/' => Token::Slash,
            b'%' => Token::Percent,
            b'!' => Token::Bang,
            b';' => {
                i += 1;
                continue;
            }
            _ => return Err("unexpected character".to_string()),
        };
        tokens.push(tok);
        i += 1;
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}

struct ExprParser {
    tokens: Vec<Token>,
    pos: usize,
}

impl ExprParser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        if self.peek() == expected {
            self.advance();
            Ok(())
        } else {
            Err("unexpected token".to_string())
        }
    }

    fn parse_statement(&mut self) -> Result<Statement, String> {
        let (name, is_var) = match self.advance() {
            Token::Ident(s) => (s, false),
            Token::Var(s) => (s, true),
            _ => return Err("expected identifier or $var at statement start".to_string()),
        };
        self.expect(&Token::Eq)?;
        let expr = self.parse_expr()?;
        Ok(Statement { name, is_var, expr })
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_or()?;
        if matches!(self.peek(), Token::Question) {
            self.advance();
            let then_expr = self.parse_expr()?;
            self.expect(&Token::Colon)?;
            let else_expr = self.parse_expr()?;
            return Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            });
        }
        Ok(cond)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Token::OrOr) {
            self.advance();
            let right = self.parse_and()?;
            left = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_equality()?;
        while matches!(self.peek(), Token::AndAnd) {
            self.advance();
            let right = self.parse_equality()?;
            left = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.peek() {
                Token::EqEq => BinaryOp::Eq,
                Token::NotEq => BinaryOp::Neq,
                _ => break,
            };
            self.advance();
            let right = self.parse_comparison()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_term()?;
        loop {
            let op = match self.peek() {
                Token::Lt => BinaryOp::Lt,
                Token::Le => BinaryOp::Le,
                Token::Gt => BinaryOp::Gt,
                Token::Ge => BinaryOp::Ge,
                _ => break,
            };
            self.advance();
            let right = self.parse_term()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match self.peek() {
                Token::Plus => BinaryOp::Add,
                Token::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_factor()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Token::Star => BinaryOp::Mul,
                Token::Slash => BinaryOp::Div,
                Token::Percent => BinaryOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Token::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                })
            }
            Token::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                Token::Dot => {
                    self.advance();
                    let field = match self.advance() {
                        Token::Ident(s) => s,
                        _ => return Err("expected field name after .".to_string()),
                    };
                    expr = Expr::Member {
                        object: Box::new(expr),
                        field,
                    };
                }
                Token::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    self.expect(&Token::RBracket)?;
                    expr = Expr::Index {
                        object: Box::new(expr),
                        index: Box::new(index),
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, String> {
        self.expect(&Token::LParen)?;
        let mut args = Vec::new();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            args.push(self.parse_expr()?);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }
        self.expect(&Token::RParen)?;
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.advance() {
            Token::Null => Ok(Expr::Null),
            Token::Bool(b) => Ok(Expr::Bool(b)),
            Token::Num(n) => Ok(Expr::Num(n)),
            Token::Str(s) => Ok(Expr::Str(s)),
            Token::Var(v) => Ok(Expr::Var(v)),
            Token::AtIdent(name) => {
                let args = if matches!(self.peek(), Token::LParen) {
                    self.parse_arg_list()?
                } else {
                    Vec::new()
                };
                Ok(Expr::Action(ActionExpr { name, args }))
            }
            Token::Ident(name) => {
                if matches!(self.peek(), Token::LParen) {
                    let args = self.parse_arg_list()?;
                    Ok(Expr::Call { name, args })
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            Token::LParen => {
                let e = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(e)
            }
            Token::LBracket => {
                let mut items = Vec::new();
                while !matches!(self.peek(), Token::RBracket | Token::Eof) {
                    items.push(self.parse_expr()?);
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(Expr::Array(items))
            }
            Token::LBrace => {
                let mut entries = Vec::new();
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    let key = match self.advance() {
                        Token::Ident(s) | Token::Str(s) => s,
                        _ => return Err("expected object key".to_string()),
                    };
                    self.expect(&Token::Colon)?;
                    let val = self.parse_expr()?;
                    entries.push((key, val));
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(&Token::RBrace)?;
                Ok(Expr::Object(entries))
            }
            _ => Err("unexpected token in expression".to_string()),
        }
    }
}

pub fn parse_statement_str(line: &str) -> Result<Statement, String> {
    let tokens = tokenize(line)?;
    let mut parser = ExprParser::new(tokens);
    parser.parse_statement()
}

pub(crate) fn starts_root_call(line: &str, names: &[&str]) -> bool {
    let Some((target, expr)) = line.split_once('=') else {
        return false;
    };
    let name = expr
        .trim_start()
        .split(|c: char| c == '(' || c.is_whitespace())
        .next();
    target.trim() == "root" && name.is_some_and(|name| names.contains(&name))
}

pub(crate) fn parse_bounded_statement(line: &str) -> Result<Statement, String> {
    let tokens = tokenize(line)?;
    if tokens.len() > 64 {
        return Err("OpenUI statement is too complex".into());
    }
    let mut parser = ExprParser::new(tokens);
    let statement = parser.parse_statement()?;
    parser.expect(&Token::Eof)?;
    Ok(statement)
}

/// Incremental, line-oriented OpenUI Lang 1.0 streaming parser.
/// Handles multi-line balanced expressions, skips markdown fences/comments,
/// and commits each complete statement immediately as chunks arrive.
#[derive(Debug, Clone, Default)]
pub struct StreamingParser {
    pub program: Program,
    pub raw_lines: Vec<String>,
    pending: String,
    stmt_buf: String,
    paren_depth: i32,
    bracket_depth: i32,
    brace_depth: i32,
    in_string: Option<u8>,
    escaped: bool,
}

impl StreamingParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Feeds an incoming text chunk and returns the names of newly parsed statements.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<String> {
        let mut added = Vec::new();
        for ch in chunk.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                let line = core::mem::take(&mut self.pending);
                if let Some(name) = self.process_line(&line) {
                    added.push(name);
                }
            } else {
                self.pending.push(ch);
            }
        }
        added
    }

    /// Flushes any trailing buffered statement at end-of-stream.
    pub fn finish(&mut self) -> Vec<String> {
        let mut added = Vec::new();
        if !self.pending.is_empty() {
            let line = core::mem::take(&mut self.pending);
            if let Some(name) = self.process_line(&line) {
                added.push(name);
            }
        }
        if !self.stmt_buf.trim().is_empty() {
            let buf = core::mem::take(&mut self.stmt_buf);
            self.reset_nesting();
            if let Ok(stmt) = parse_statement_str(&buf) {
                let name = if stmt.is_var {
                    alloc::format!("${}", stmt.name)
                } else {
                    stmt.name.clone()
                };
                self.program.upsert(stmt);
                added.push(name);
            }
        }
        added
    }

    fn reset_nesting(&mut self) {
        self.paren_depth = 0;
        self.bracket_depth = 0;
        self.brace_depth = 0;
        self.in_string = None;
        self.escaped = false;
    }

    fn scan_nesting(&mut self, line: &str) {
        for b in line.bytes() {
            if let Some(q) = self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == q {
                    self.in_string = None;
                }
                continue;
            }
            match b {
                b'"' | b'\'' => self.in_string = Some(b),
                b'(' => self.paren_depth += 1,
                b')' => self.paren_depth = (self.paren_depth - 1).max(0),
                b'[' => self.bracket_depth += 1,
                b']' => self.bracket_depth = (self.bracket_depth - 1).max(0),
                b'{' => self.brace_depth += 1,
                b'}' => self.brace_depth = (self.brace_depth - 1).max(0),
                _ => {}
            }
        }
    }

    fn process_line(&mut self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            return None;
        }
        if self.stmt_buf.is_empty() && (trimmed.starts_with("//") || trimmed.starts_with('#')) {
            return None;
        }

        if self.raw_lines.len() >= 120 {
            self.raw_lines.remove(0);
        }
        self.raw_lines.push(trimmed.to_string());

        if !self.stmt_buf.is_empty() {
            self.stmt_buf.push('\n');
        }
        self.stmt_buf.push_str(trimmed);
        self.scan_nesting(trimmed);

        if self.in_string.is_none()
            && self.paren_depth == 0
            && self.bracket_depth == 0
            && self.brace_depth == 0
        {
            let full = core::mem::take(&mut self.stmt_buf);
            self.reset_nesting();
            if let Ok(stmt) = parse_statement_str(&full) {
                let name = if stmt.is_var {
                    alloc::format!("${}", stmt.name)
                } else {
                    stmt.name.clone()
                };
                self.program.upsert(stmt);
                return Some(name);
            }
        }
        None
    }
}
