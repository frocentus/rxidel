//! Abstract syntax tree for the XPath/XQuery/JSONiq dialect understood by
//! rxidel.

use std::collections::HashMap;

use crate::value::{Item, Sequence};

#[derive(Clone, Debug, Default)]
pub struct Prolog {
    pub version: Option<String>,
    pub variables: Vec<VarDecl>,
    pub functions: Vec<FunctionDecl>,
    pub namespaces: Vec<(String, String)>,
    pub default_element_namespace: Option<String>,
    pub default_function_namespace: Option<String>,
    pub default_collation: Option<String>,
    pub base_uri: Option<String>,
    pub context_item: Option<Box<Expr>>,
    pub context_item_type: Option<String>,
    pub context_item_external: bool,
    pub boundary_space_preserve: Option<bool>,
    pub ordering_ordered: Option<bool>,
    pub construction_preserve: Option<bool>,
    pub copy_namespaces_preserve: Option<bool>,
    pub copy_namespaces_inherit: Option<bool>,
    pub options: Vec<(String, String)>,
    pub decimal_formats: Vec<String>,
    pub imports: Vec<ModuleImport>,
}

impl Prolog {
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
            && self.functions.is_empty()
            && self.namespaces.is_empty()
            && self.default_element_namespace.is_none()
            && self.default_function_namespace.is_none()
            && self.default_collation.is_none()
            && self.base_uri.is_none()
            && self.context_item.is_none()
            && !self.context_item_external
            && self.boundary_space_preserve.is_none()
            && self.ordering_ordered.is_none()
            && self.construction_preserve.is_none()
            && self.copy_namespaces_preserve.is_none()
            && self.copy_namespaces_inherit.is_none()
            && self.options.is_empty()
            && self.decimal_formats.is_empty()
            && self.imports.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct ModuleImport {
    pub prefix: Option<String>,
    pub uri: String,
    pub locations: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct VarDecl {
    pub name: String,
    pub external: bool,
    pub expr: Option<Expr>,
    pub type_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: Option<String>,
    pub body: Expr,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub type_name: Option<String>,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum FunctionKind {
    Closure {
        params: Vec<Param>,
        body: Expr,
        captured: Vec<HashMap<String, Sequence>>,
    },
    Named(String),
}

#[derive(Clone, Debug)]
pub struct FunctionValue {
    pub name: Option<String>,
    pub kind: FunctionKind,
    pub arity: Option<usize>,
}

impl FunctionValue {
    pub fn closure(params: Vec<Param>, body: Expr, captured: Vec<HashMap<String, Sequence>>) -> FunctionValue {
        let arity = params.iter().filter(|p| p.default.is_none()).count();
        FunctionValue {
            name: None,
            kind: FunctionKind::Closure { params, body, captured },
            arity: Some(arity),
        }
    }

    pub fn named(name: &str, arity: usize) -> FunctionValue {
        FunctionValue {
            name: Some(name.to_string()),
            kind: FunctionKind::Named(name.to_string()),
            arity: Some(arity),
        }
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum CtorPart {
    Text(String),
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct AttrCtor {
    pub name: String,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub enum NodeCtor {
    Element {
        name: String,
        attrs: Vec<AttrCtor>,
        children: Vec<Expr>,
    },
    ComputedElement {
        name: Option<Box<Expr>>,
        name_static: Option<String>,
        body: Box<Expr>,
    },
    Attribute {
        name: String,
        value: Box<Expr>,
    },
    ComputedAttribute {
        name: Box<Expr>,
        value: Box<Expr>,
    },
    Text(Box<Expr>),
    Comment(Box<Expr>),
    ProcessingInstruction {
        target: Option<String>,
        target_expr: Option<Box<Expr>>,
        value: Box<Expr>,
    },
    Document(Box<Expr>),
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Expr {
    Empty,
    ContextItem,
    Literal(Item),
    Var(String),
    Sequence(Vec<Expr>),
    Array(Vec<Expr>),
    Object(Vec<(Expr, Expr)>),
    MapCtor(Vec<(Expr, Expr)>),
    ArrayCtor(Box<Expr>),
    Prolog {
        prolog: Prolog,
        body: Box<Expr>,
    },
    Assign {
        target: AssignTarget,
        value: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Range {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Flwor {
        clauses: Vec<FlworClause>,
        return_expr: Box<Expr>,
    },
    TryCatch {
        body: Box<Expr>,
        catches: Vec<CatchClause>,
    },
    Quantified {
        every: bool,
        bindings: Vec<ForBinding>,
        satisfies: Box<Expr>,
    },
    Path {
        base: PathBase,
        steps: Vec<Step>,
    },
    Filter {
        base: Box<Expr>,
        predicates: Vec<Expr>,
    },
    SimpleMap {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    FunctionCall {
        name: String,
        args: Vec<Expr>,
    },
    DynamicCall {
        base: Box<Expr>,
        args: Vec<Expr>,
    },
    Lookup {
        base: Box<Expr>,
        key: LookupKey,
    },
    NamedFunctionRef {
        name: String,
        arity: usize,
    },
    Closure {
        params: Vec<Param>,
        body: Box<Expr>,
    },
    Switch {
        operand: Box<Expr>,
        cases: Vec<(Vec<Expr>, Expr)>,
        default: Option<Box<Expr>>,
    },
    Typeswitch {
        operand: Box<Expr>,
        cases: Vec<TypeswitchCase>,
        default: Option<TypeswitchDefault>,
    },
    Constructor(NodeCtor),
    StringCtor(Vec<CtorPart>),
    Cast {
        expr: Box<Expr>,
        type_name: String,
        optional: bool,
        castable: bool,
    },
    InstanceOf {
        expr: Box<Expr>,
        type_name: String,
        negated: bool,
    },
}

#[derive(Clone, Debug)]
pub enum AssignTarget {
    Var(String),
    /// Assignment through object/array lookups starting at a global variable,
    /// e.g. `$json("a") := 12` or `$json?1?c := 10`.
    Property {
        root_var: String,
        path: Vec<LookupKey>,
    },
}

#[derive(Clone, Debug)]
pub enum LookupKey {
    Wildcard,
    Key(Box<Expr>),
    Name(String),
    Integer(i64),
}

#[derive(Clone, Debug)]
pub enum PathBase {
    Root,
    Context,
    Expr(Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub axis: Axis,
    pub test: NodeTest,
    pub predicates: Vec<Expr>,
    /// When present this is a general XPath 3 step expression
    /// (`/ (expr)`, `/ doc(...)`, ...) evaluated with each context item.
    pub expr: Option<Box<Expr>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Child,
    Descendant,
    DescendantOrSelf,
    Attribute,
    SelfAxis,
    Parent,
    Ancestor,
    AncestorOrSelf,
    FollowingSibling,
    PrecedingSibling,
    Following,
    Preceding,
}

#[derive(Clone, Debug)]
pub enum NodeTest {
    Name(NameTest),
    AnyNode,
    Text,
    Comment,
    ProcessingInstruction(Option<String>),
    Element(Option<String>),
    Attribute(Option<String>),
    Document,
}

#[derive(Clone, Debug)]
pub enum NameTest {
    Wildcard,
    QName(String),
    AnyPrefixLocal(String),
    PrefixAny(String),
    NamespaceWildcard(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Plus,
    Minus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Idiv,
    Mod,
    Concat,
    And,
    Or,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    ValueEq,
    ValueNe,
    ValueLt,
    ValueLe,
    ValueGt,
    ValueGe,
    Is,
    Before,
    After,
    Union,
    Intersect,
    Except,
}

#[derive(Clone, Debug)]
pub enum FlworClause {
    For { bindings: Vec<ForBinding> },
    ForPattern { pattern: String, expr: Expr },
    Let { bindings: Vec<(String, Expr)> },
    LetPattern { pattern: String, expr: Expr },
    Where(Expr),
    GroupBy(Vec<GroupSpec>),
    OrderBy(Vec<OrderSpec>),
    Count(String),
}

#[derive(Clone, Debug)]
pub struct GroupSpec {
    pub name: String,
    pub expr: Expr,
}

#[derive(Clone, Debug)]
pub struct TypeswitchCase {
    pub var: Option<String>,
    pub type_name: String,
    pub expr: Expr,
}

#[derive(Clone, Debug)]
pub struct TypeswitchDefault {
    pub var: Option<String>,
    pub expr: Box<Expr>,
}

#[derive(Clone, Debug)]
pub enum ErrorTest {
    Wildcard,
    Name(String),
}

#[derive(Clone, Debug)]
pub struct CatchClause {
    pub test: ErrorTest,
    pub expr: Expr,
}

#[derive(Clone, Debug)]
pub struct ForBinding {
    pub name: String,
    pub at: Option<String>,
    pub allowing_empty: bool,
    pub expr: Expr,
    pub window: Option<WindowSpec>,
}

#[derive(Clone, Debug)]
pub struct WindowSpec {
    pub sliding: bool,
    pub start_item: Option<String>,
    pub start_at: Option<String>,
    pub start_previous: Option<String>,
    pub start_next: Option<String>,
    pub start_when: Expr,
    pub end_item: Option<String>,
    pub end_at: Option<String>,
    pub end_previous: Option<String>,
    pub end_next: Option<String>,
    pub end_when: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct OrderSpec {
    pub expr: Expr,
    pub descending: bool,
    pub empty_greatest: bool,
}

/// Convenience constructors used by the parser.
impl Expr {
    pub fn string(s: impl Into<String>) -> Expr {
        Expr::Literal(Item::String(s.into()))
    }
}
