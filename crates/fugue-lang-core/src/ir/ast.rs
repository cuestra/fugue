//! Syntax tree for the core source language.

use crate::ir::Span;

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Import(ImportDecl),
    Enum(EnumDecl),
    Use(UseDecl),
    Asset(AssetDecl),
    Clock(ClockDecl),
    Node(NodeDecl),
    Binding(Binding),
    Connection(Connection),
    Record(RecordDecl),
    Const(ConstDecl),
    Structure(StructureDecl),
    Handler(HandlerDecl),
    Module(ModuleDecl),
    Function(FunctionDecl),
    Test(TestDecl),
    Unsupported(UnsupportedDecl),
    Deploy(Vec<DeployStmt>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub names: Vec<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub names: Vec<UseName>,
    pub glob: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UseName {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssetDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub path: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClockDecl {
    pub name: String,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeDecl {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    Let,
    Signal,
    Event,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub placement: Option<String>,
    pub kind: BindingKind,
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub expr: Expr,
    /// Optional capability required from a host before it may write this input.
    pub capability: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub placement: Option<String>,
    pub target: Expr,
    pub source: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructureDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordDecl {
    pub name: String,
    pub fields: Vec<RecordField>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordField {
    pub name: String,
    pub ty: TypeExpr,
    /// Default value used when a constructor omits this field.
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HandlerStmt {
    Action(ActionStmt),
    If {
        condition: Expr,
        then_branch: Vec<HandlerStmt>,
        else_branch: Vec<HandlerStmt>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<RecordField>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Wildcard,
    Literal {
        value: Literal,
        span: Span,
    },
    Variant {
        path: Vec<String>,
        fields: Vec<String>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HandlerDecl {
    pub event: Expr,
    /// Optional `on event(payload) { ... }` binding for the event payload.
    pub payload: Option<String>,
    pub bindings: Vec<LocalBinding>,
    /// Top-level unconditional actions, kept for simple handler lowering.
    pub actions: Vec<ActionStmt>,
    pub statements: Vec<HandlerStmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<FunctionParam>,
    pub return_type: TypeExpr,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestDecl {
    pub name: String,
    pub body: TestBody,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TestBody {
    /// `test "name" { let ...; BoolExpression }`
    Pure(Expr),
    /// `test "name" using virtual { statements... }`
    Virtual(Vec<TestStmt>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TestStmt {
    Emit {
        name: String,
        value: Option<Expr>,
        span: Span,
    },
    Advance {
        duration: Expr,
        span: Span,
    },
    Assert {
        condition: Expr,
        span: Span,
    },
    AssertEffectsCount {
        comparison: BinaryOp,
        expected: Expr,
        span: Span,
    },
    AssertEffectsOrder {
        labels: Vec<String>,
        span: Span,
    },
    AssertNoEffectsDuring {
        duration: Expr,
        span: Span,
    },
    AssertEventuallyWithin {
        duration: Expr,
        condition: Expr,
        span: Span,
    },
    AssertAlwaysFor {
        duration: Expr,
        condition: Expr,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionParam {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalBinding {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDecl {
    pub name: String,
    pub params: Vec<ModuleParam>,
    pub members: Vec<ModuleMember>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleParam {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulePortDirection {
    Input,
    Output,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModuleMember {
    Port {
        direction: ModulePortDirection,
        name: String,
        ty: TypeExpr,
        /// Optional host capability required by an input port.
        capability: Option<String>,
        span: Span,
    },
    State {
        name: String,
        ty: TypeExpr,
        expr: Expr,
        span: Span,
    },
    Expand(ExpandDecl),
    Item(Item),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpandDecl {
    pub index: Option<String>,
    pub item: String,
    pub list: Expr,
    pub body: Vec<ModuleMember>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstructField {
    pub name: String,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionStmt {
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnsupportedDecl {
    pub keyword: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeployStmt {
    Place {
        target: Vec<String>,
        node: String,
        span: Span,
    },
    Edge {
        target: Expr,
        source: Expr,
        properties: Vec<(String, Expr)>,
        span: Span,
    },
    Unsupported {
        keyword: String,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExpr {
    Path {
        path: Vec<String>,
        args: Vec<TypeExpr>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Integer(i64),
    Number { value: f64, unit: Option<String> },
    String(String),
    Bool(bool),
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Mul,
    Div,
    Add,
    Sub,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
    Pipe,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Path {
        segments: Vec<String>,
        qualified: bool,
        span: Span,
    },
    Literal {
        value: Literal,
        span: Span,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        value: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Tuple {
        values: Vec<Expr>,
        span: Span,
    },
    List {
        values: Vec<Expr>,
        span: Span,
    },
    Construct {
        path: Vec<String>,
        fields: Vec<ConstructField>,
        span: Span,
    },
    Action {
        statements: Vec<ActionStmt>,
        span: Span,
    },
    If {
        condition: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
        span: Span,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Block {
        bindings: Vec<LocalBinding>,
        result: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Path { span, .. }
            | Expr::Literal { span, .. }
            | Expr::Call { span, .. }
            | Expr::Unary { span, .. }
            | Expr::Binary { span, .. }
            | Expr::Tuple { span, .. }
            | Expr::List { span, .. }
            | Expr::Construct { span, .. }
            | Expr::Action { span, .. }
            | Expr::Match { span, .. }
            | Expr::If { span, .. }
            | Expr::Block { span, .. } => *span,
        }
    }
}
