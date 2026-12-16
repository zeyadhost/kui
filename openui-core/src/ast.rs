use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionExpr {
    pub name: String,
    pub args: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Ident(String),
    Var(String),
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Function {
        function: crate::functions::Function,
        args: Vec<Expr>,
    },
    Action(ActionExpr),
    Member {
        object: Box<Expr>,
        field: String,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub offset: usize,
    pub source_len: usize,
    pub name: String,
    pub is_var: bool,
    pub expr: Expr,
}

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub statements: Vec<Statement>,
    // A forward reference can still arrive before StreamingParser::finish.
    pub(crate) streaming: bool,
}

impl Program {
    pub fn upsert(&mut self, stmt: Statement) {
        if let Some(existing) = self
            .statements
            .iter_mut()
            .find(|s| s.name == stmt.name && s.is_var == stmt.is_var)
        {
            *existing = stmt;
        } else {
            self.statements.push(stmt);
        }
    }

    pub fn find(&self, name: &str) -> Option<&Statement> {
        self.statements.iter().find(|s| !s.is_var && s.name == name)
    }

    pub fn root_name(&self) -> Option<&str> {
        if let Some(s) = self.find("root") {
            return Some(s.name.as_str());
        }
        self.first_window().map(|s| s.name.as_str())
    }

    pub(crate) fn first_window(&self) -> Option<&Statement> {
        // Upsert keeps the old vector slot but replaces the source offset.
        self.statements
            .iter()
            .filter(|s| !s.is_var && matches!(&s.expr, Expr::Call { name, .. } if name == "Window"))
            .min_by_key(|s| s.offset)
    }
}
