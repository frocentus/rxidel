//! Evaluator for the XPath/XQuery/JSONiq AST.

use std::cmp::Ordering;
use std::collections::HashMap;

use bigdecimal::{BigDecimal, RoundingMode, ToPrimitive};

use crate::dom::{NodeKindTag, NodeRef};
use crate::runtime::{load_module_file, resolve_module_path, Runtime};
use crate::value::*;
use crate::xpath::ast::*;
use crate::xpath::functions::call_builtin;

#[derive(Clone, Debug)]
pub struct XError {
    pub code: String,
    pub message: String,
}

impl XError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> XError {
        XError {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for XError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

impl std::error::Error for XError {}

type XResult<T> = Result<T, XError>;

#[derive(Clone, Debug)]
pub struct Focus {
    pub item: Item,
    pub position: usize,
    pub size: usize,
}

#[derive(Clone, Debug, Default)]
pub struct EvalCtx {
    pub focus: Option<Focus>,
    pub vars: Vec<HashMap<String, Sequence>>,
}

impl EvalCtx {
    pub fn new(item: Option<Item>) -> EvalCtx {
        EvalCtx {
            focus: item.map(|it| Focus {
                item: it,
                position: 1,
                size: 1,
            }),
            vars: Vec::new(),
        }
    }

    pub fn with_item(&self, item: Item) -> EvalCtx {
        let mut c = self.clone();
        c.focus = Some(Focus {
            item,
            position: 1,
            size: 1,
        });
        c
    }

    pub fn with_focus(&self, item: Item, position: usize, size: usize) -> EvalCtx {
        let mut c = self.clone();
        c.focus = Some(Focus {
            item,
            position,
            size,
        });
        c
    }

    pub fn context_item(&self) -> Option<&Item> {
        self.focus.as_ref().map(|f| &f.item)
    }

    pub fn position(&self) -> usize {
        self.focus.as_ref().map(|f| f.position).unwrap_or(1)
    }

    pub fn size(&self) -> usize {
        self.focus.as_ref().map(|f| f.size).unwrap_or(1)
    }

    pub fn push_var(&self, name: &str, seq: Sequence) -> EvalCtx {
        let mut c = self.clone();
        let mut frame = HashMap::new();
        frame.insert(name.to_string(), seq);
        c.vars.push(frame);
        c
    }

    pub fn push_frame(&self, frame: HashMap<String, Sequence>) -> EvalCtx {
        let mut c = self.clone();
        c.vars.push(frame);
        c
    }

    pub fn resolve_local(&self, name: &str) -> Option<&Sequence> {
        for frame in self.vars.iter().rev() {
            if let Some(v) = frame.get(name) {
                return Some(v);
            }
        }
        None
    }
}

impl Runtime {
    /// JSONiq/deprecated modes allow implicit object/array casts; the
    /// standard and unified modes reject them with a type error.
    pub fn json_implicit_ops(&self) -> bool {
        matches!(
            self.config.json_mode.to_ascii_lowercase().as_str(),
            "jsoniq" | "deprecated"
        )
    }

    pub fn effective_boolean(&self, seq: &[Item]) -> XResult<bool> {
        if seq.len() == 1 && matches!(&seq[0], Item::Object(_) | Item::Array(_)) {
            if !self.json_implicit_ops() {
                return Err(XError::new(
                    "FORG0006",
                    "object or array cannot be used as a boolean in this JSON mode",
                ));
            }
            return Ok(true);
        }
        match seq {
            [] => Ok(false),
            [item] => {
                if item.is_node() {
                    return Ok(true);
                }
                let annotation = item.annotation();
                match item.untyped() {
                    Item::Bool(_) | Item::Int(_) | Item::Float(_) => Ok(item.to_bool()),
                    Item::String(_) if is_decimal(item) => Ok(item.to_bool()),
                    Item::String(text) => {
                        let allowed = matches!(
                            annotation,
                            None | Some(
                                "xs:string" | "xs:normalizedString" | "xs:token"
                                    | "xs:anyURI" | "xs:untypedAtomic"
                                    | "xs:decimal" | "xs:decimal-literal"
                                    | "xs:float" | "xs:double"
                            )
                        );
                        if allowed {
                            Ok(!text.is_empty())
                        } else {
                            Err(XError::new(
                                "FORG0006",
                                "effective boolean value is not defined for this atomic type",
                            ))
                        }
                    }
                    _ => Err(XError::new(
                        "FORG0006",
                        "effective boolean value is not defined for this item",
                    )),
                }
            }
            _ if seq[0].is_node() => Ok(true),
            _ => Err(XError::new(
                "FORG0006",
                "effective boolean value of a sequence of atomic values is undefined",
            )),
        }
    }

    pub fn eval_expr_public(&mut self, expr: &Expr, ctx: &mut EvalCtx) -> Result<Sequence, String> {
        self.eval_expr(expr, ctx).map_err(|e| e.to_string())
    }

    pub fn eval_expr(&mut self, expr: &Expr, ctx: &EvalCtx) -> XResult<Sequence> {
        if self.eval_depth > 400 {
            return Err(XError::new("XDYN0001", "expression recursion limit exceeded"));
        }
        self.eval_depth += 1;
        let result = self.eval_expr_inner(expr, ctx);
        self.eval_depth -= 1;
        result
    }

    fn eval_expr_inner(&mut self, expr: &Expr, ctx: &EvalCtx) -> XResult<Sequence> {
        match expr {
            Expr::Empty => Ok(Vec::new()),
            Expr::ContextItem => match ctx.context_item() {
                Some(it) => Ok(vec![it.clone()]),
                None => Err(XError::new("XPDY0002", "context item is absent")),
            },
            Expr::Literal(item) => Ok(vec![item.clone()]),
            Expr::Var(name) => {
                if let Some(v) = ctx.resolve_local(name) {
                    return Ok(v.clone());
                }
                // Xidel's variable names omit the leading `$`; names with a
                // prefix are stored verbatim.
                if let Some(v) = self.globals.get(name) {
                    return Ok(v.clone());
                }
                // A local variable named without prefix also matches a global.
                Err(XError::new(
                    "XPST0008",
                    format!("undeclared variable ${}", name),
                ))
            }
            Expr::Sequence(items) => {
                // A sequence of property assignments (e.g. `$json?1?c := 10,
                // $json?2?d := 20`) updates the variable multiple times but
                // yields only the final updated value.
                let all_property_assignments = !items.is_empty()
                    && items.iter().all(|e| {
                        matches!(
                            e,
                            Expr::Assign {
                                target: AssignTarget::Property { .. },
                                ..
                            }
                        )
                    });
                if all_property_assignments {
                    let mut last = Vec::new();
                    for e in items {
                        let val = self.eval_expr(e, ctx)?;
                        if !val.is_empty() {
                            last = val;
                        }
                    }
                    return Ok(last);
                }
                let mut out = Vec::new();
                for e in items {
                    out.extend(self.eval_expr(e, ctx)?);
                }
                Ok(out)
            }
            Expr::Array(members) => self.eval_array_constructor(members, ctx),
            Expr::Object(entries) => self.eval_object_constructor(entries, ctx, false),
            Expr::MapCtor(entries) => self.eval_object_constructor(entries, ctx, true),
            Expr::ArrayCtor(body) => {
                let seq = self.eval_expr(body, ctx)?;
                let members = seq.into_iter().map(|it| vec![it]).collect();
                Ok(vec![Item::Array(members)])
            }
            Expr::Prolog { prolog, body } => {
                let previous_base = self.static_base_uri.clone();
                if let Some(base) = &prolog.base_uri {
                    self.static_base_uri = Some(base.clone());
                }
                let result = (|| -> XResult<Sequence> {
                    self.eval_prolog(prolog, ctx)?;
                    let body_ctx = if let Some(expr) = &prolog.context_item {
                        let value = self.eval_expr(expr, ctx)?;
                        if value.len() > 1 {
                            return Err(XError::new(
                                "XPTY0004",
                                "a context item declaration must evaluate to at most one item",
                            ));
                        }
                        match value.first() {
                            Some(item) => ctx.with_item(item.clone()),
                            None => ctx.clone(),
                        }
                    } else {
                        ctx.clone()
                    };
                    self.eval_expr(body, &body_ctx)
                })();
                self.static_base_uri = previous_base;
                result
            }
            Expr::Assign { target, value } => {
                let val = self.eval_expr(value, ctx)?;
                match target {
                    AssignTarget::Var(name) => {
                        self.assign_global(name, val);
                        Ok(Vec::new())
                    }
                    AssignTarget::Property { root_var, path } => {
                        let root = match self.globals.get(root_var) {
                            Some(v) => v.clone(),
                            None => {
                                if let Some(v) = ctx.resolve_local(root_var) {
                                    v.clone()
                                } else {
                                    return Err(XError::new(
                                        "XPST0008",
                                        format!("undeclared variable ${} in property assignment", root_var),
                                    ));
                                }
                            }
                        };
                        let updated = set_property_path(&root, path, val, ctx, self)?;
                        self.assign_global_silent(root_var, updated.clone());
                        Ok(updated)
                    }
                }
            }
            Expr::Unary { op, expr } => {
                let seq = self.eval_expr(expr, ctx)?;
                if seq.is_empty() {
                    return Ok(Vec::new());
                }
                let first = &seq[0];
                match op {
                    UnaryOp::Plus => {
                        let n = numeric_item(first).ok_or_else(|| XError::new("XPTY0004", "unary + requires a number"))?;
                        Ok(vec![n.0])
                    }
                    UnaryOp::Minus => {
                        let n = numeric_item(first).ok_or_else(|| XError::new("XPTY0004", "unary - requires a number"))?;
                        Ok(vec![negate_number(n)])
                    }
                }
            }
            Expr::Binary { op, lhs, rhs } => self.eval_binary(*op, lhs, rhs, ctx),
            Expr::Range { lhs, rhs } => {
                let l = self.eval_expr(lhs, ctx)?;
                let r = self.eval_expr(rhs, ctx)?;
                if l.is_empty() || r.is_empty() {
                    return Ok(Vec::new());
                }
                let a = l[0]
                    .to_i64()
                    .ok_or_else(|| XError::new("XPTY0004", "range start is not an integer"))?;
                let b = r[0]
                    .to_i64()
                    .ok_or_else(|| XError::new("XPTY0004", "range end is not an integer"))?;
                if a > b {
                    return Ok(Vec::new());
                }
                if b - a > 10_000_000 {
                    return Err(XError::new("XDYN0001", "range is too large"));
                }
                Ok((a..=b).map(Item::Int).collect())
            }
            Expr::If { cond, then_expr, else_expr } => {
                let c = self.eval_expr(cond, ctx)?;
                if self.effective_boolean(&c)? {
                    self.eval_expr(then_expr, ctx)
                } else {
                    self.eval_expr(else_expr, ctx)
                }
            }
            Expr::Flwor { clauses, return_expr } => self.eval_flwor(clauses, return_expr, ctx),
            Expr::TryCatch { body, catches } => match self.eval_expr(body, ctx) {
                Ok(seq) => Ok(seq),
                Err(error) => {
                    for clause in catches {
                        if error_test_matches(&clause.test, &error.code) {
                            let c = ctx.push_frame(error_variables(&error));
                            return self.eval_expr(&clause.expr, &c);
                        }
                    }
                    Err(error)
                }
            },
            Expr::Quantified { every, bindings, satisfies } => {
                let results = self.eval_quantified(*every, bindings, satisfies, ctx, 0)?;
                Ok(vec![Item::Bool(results)])
            }
            Expr::Path { base, steps } => self.eval_path(base, steps, ctx),
            Expr::Filter { base, predicates } => {
                let seq = self.eval_expr(base, ctx)?;
                self.apply_predicates(seq, predicates, ctx)
            }
            Expr::SimpleMap { lhs, rhs } => {
                let seq = self.eval_expr(lhs, ctx)?;
                let mut out = Vec::new();
                let size = seq.len();
                for (i, item) in seq.into_iter().enumerate() {
                    let c = ctx.with_focus(item, i + 1, size);
                    out.extend(self.eval_expr(rhs, &c)?);
                }
                Ok(out)
            }
            Expr::FunctionCall { name, args } => {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(a, ctx)?);
                }
                self.call_function(name, arg_vals, ctx)
            }
            Expr::DynamicCall { base, args } => {
                let base_seq = self.eval_expr(base, ctx)?;
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(a, ctx)?);
                }
                self.eval_dynamic_call(base_seq, arg_vals, ctx)
            }
            Expr::Lookup { base, key } => {
                if let Expr::Var(name) = base.as_ref() {
                    let borrowed = ctx
                        .resolve_local(name)
                        .or_else(|| self.globals.get(name));
                    if let Some(result) = borrowed.and_then(|values| lookup_borrowed(values, key)) {
                        return Ok(result);
                    }
                }
                let base_seq = self.eval_expr(base, ctx)?;
                self.eval_lookup(base_seq, key, ctx)
            }
            Expr::NamedFunctionRef { name, arity } => {
                Ok(vec![Item::Function(std::rc::Rc::new(FunctionValue::named(name, *arity)))])
            }
            Expr::Closure { params, body } => Ok(vec![Item::Function(std::rc::Rc::new(FunctionValue::closure(
                params.clone(),
                (**body).clone(),
                ctx.vars.clone(),
            )))]),
            Expr::Switch { operand, cases, default } => {
                let value = self.eval_expr(operand, ctx)?;
                for (case_values, result) in cases {
                    let mut matched = false;
                    for ce in case_values {
                        let cv = self.eval_expr(ce, ctx)?;
                        if let (Some(a), Some(b)) = (value.first(), cv.first()) {
                            if compare_with_operator(a, b, "=") {
                                matched = true;
                                break;
                            }
                        }
                    }
                    if matched {
                        return self.eval_expr(result, ctx);
                    }
                }
                if let Some(d) = default {
                    self.eval_expr(d, ctx)
                } else {
                    Ok(Vec::new())
                }
            }
            Expr::Typeswitch {
                operand,
                cases,
                default,
            } => {
                let value = self.eval_expr(operand, ctx)?;
                for case in cases {
                    if instance_of(&value, &case.type_name) {
                        let c = match &case.var {
                            Some(name) => ctx.push_var(name, value.clone()),
                            None => ctx.clone(),
                        };
                        return self.eval_expr(&case.expr, &c);
                    }
                }
                if let Some(default) = default {
                    let c = match &default.var {
                        Some(name) => ctx.push_var(name, value),
                        None => ctx.clone(),
                    };
                    return self.eval_expr(&default.expr, &c);
                }
                Err(XError::new(
                    "XPTY0004",
                    "typeswitch operand matched no case and no default branch was given",
                ))
            }
            Expr::Constructor(ctor) => self.eval_constructor(ctor, ctx),
            Expr::StringCtor(parts) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        CtorPart::Text(t) => out.push_str(t),
                        CtorPart::Expr(e) => {
                            let seq = self.eval_expr(e, ctx)?;
                            let atoms = atomize(&seq).unwrap_or_default();
                            out.push_str(&atoms.iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" "));
                        }
                    }
                }
                Ok(vec![Item::String(out)])
            }
            Expr::Cast { expr, type_name, optional, castable } => {
                let seq = self.eval_expr(expr, ctx)?;
                let local = type_name.rsplit(':').next().unwrap_or(type_name);
                if *castable {
                    let ok = if seq.is_empty() {
                        *optional
                    } else if seq.len() == 1 {
                        cast_item(&seq[0], local).is_ok()
                    } else {
                        false
                    };
                    return Ok(vec![Item::Bool(ok)]);
                }
                if seq.is_empty() {
                    if *optional {
                        return Ok(Vec::new());
                    }
                    return Err(XError::new("XPTY0004", format!("cannot cast empty sequence to {}", type_name)));
                }
                if seq.len() > 1 {
                    return Err(XError::new("XPTY0004", "cast operand is a sequence of more than one item"));
                }
                Ok(vec![cast_item(&seq[0], local)?])
            }
            Expr::InstanceOf { expr, type_name, negated } => {
                let seq = self.eval_expr(expr, ctx)?;
                let ok = instance_of(&seq, type_name);
                Ok(vec![Item::Bool(if *negated { !ok } else { ok })])
            }
        }
    }

    fn eval_array_constructor(&mut self, members: &[Expr], ctx: &EvalCtx) -> XResult<Sequence> {
        let mode = self.config.json_mode.to_ascii_lowercase();
        if mode == "jsoniq" || mode == "deprecated" {
            // JSONiq array literals flatten the items of each member
            // expression into individual array members; empty sequences add
            // nothing.
            let mut out: Vec<Sequence> = Vec::new();
            for e in members {
                let seq = self.eval_expr(e, ctx)?;
                for it in seq {
                    let item = if mode == "jsoniq" {
                        copy_item_jsoniq(&it)
                    } else {
                        it
                    };
                    out.push(vec![item]);
                }
            }
            Ok(vec![Item::Array(out)])
        } else {
            let mut out = Vec::new();
            for e in members {
                out.push(self.eval_expr(e, ctx)?);
            }
            Ok(vec![Item::Array(out)])
        }
    }

    fn eval_object_constructor(&mut self, entries: &[(Expr, Expr)], ctx: &EvalCtx, is_map: bool) -> XResult<Sequence> {
        let mode = self.config.json_mode.to_ascii_lowercase();
        let mut props: Vec<(String, Sequence)> = Vec::new();
        for (k, v) in entries {
            let key_seq = self.eval_expr(k, ctx)?;
            let keys = atomize(&key_seq).map_err(|e| XError::new("XPTY0004", e))?;
            let vseq = self.eval_expr(v, ctx)?;
            let value: Sequence = if !is_map && mode == "jsoniq" {
                // JSONiq object properties hold a single item: empty ->
                // null, a sequence -> an array, nodes are detached copies.
                if vseq.is_empty() {
                    vec![Item::Null]
                } else if vseq.len() == 1 {
                    vec![copy_item_jsoniq(&vseq[0])]
                } else {
                    vec![Item::Array(
                        vseq.iter().map(|it| vec![copy_item_jsoniq(it)]).collect(),
                    )]
                }
            } else {
                vseq
            };
            for kit in keys {
                let key = kit.string_value();
                object_set(&mut props, &key, value.clone());
            }
        }
        Ok(vec![Item::Object(props)])
    }

    fn eval_prolog(&mut self, prolog: &Prolog, ctx: &EvalCtx) -> XResult<()> {
        if let Some(version) = &prolog.version {
            self.query_version = Some(version.clone());
        }
        // Register module imports first (functions can call imported functions).
        for imp in &prolog.imports {
            self.import_module(imp)?;
        }
        for f in &prolog.functions {
            self.functions.insert(f.name.clone(), f.clone());
        }
        // Buffer function names that have been imported with local prefixes.
        for v in &prolog.variables {
            let value = if v.external {
                if let Some(existing) = self.config.external_vars.get(&v.name).cloned() {
                    existing
                } else if let Some(existing) = self.globals.get(&v.name).cloned() {
                    existing
                } else if let Ok(env_val) = std::env::var(&v.name) {
                    vec![Item::String(env_val)]
                } else if let Some(default) = &v.expr {
                    self.eval_expr(default, &EvalCtx::new(None))?
                } else {
                    Vec::new()
                }
            } else if let Some(e) = &v.expr {
                self.eval_expr(e, ctx)?
            } else {
                Vec::new()
            };
            let value = if let Some(tn) = &v.type_name {
                coerce_declared_sequence(value, tn)?
            } else {
                value
            };
            self.globals.insert(v.name.clone(), value.clone());
            self.history.entry(v.name.clone()).or_default().push(value);
        }
        Ok(())
    }

    fn import_module(&mut self, imp: &ModuleImport) -> XResult<()> {
        let mut path_opt: Option<String> = None;
        // Explicit `at` locations, resolved relative to the query file (when
        // there is one), directly, or via --module-path.
        let query_base = self.query_base_dir.clone();
        for loc in &imp.locations {
            if let Some(p) = resolve_module_path(self, loc, query_base.as_deref().map(std::path::Path::new)) {
                path_opt = Some(p);
                break;
            }
        }
        // A module supplied with --module and matching the import prefix.
        if path_opt.is_none() {
            for (p, pth) in &self.config.cli_modules {
                if p.as_deref() == imp.prefix.as_deref() {
                    if let Some(found) = resolve_module_path(self, pth, None) {
                        path_opt = Some(found);
                        break;
                    }
                }
            }
        }
        if path_opt.is_none() {
            // Maybe it was already preloaded and only referenced by URI.
            if self.namespace_imports.contains_key(&imp.uri) {
                return Ok(());
            }
            return Err(XError::new(
                "XQST0059",
                format!("cannot locate module for import `{}`", imp.uri),
            ));
        }
        let path = path_opt.unwrap();
        load_module_file(self, &path, imp.prefix.as_deref()).map_err(|e| XError::new("XQST0059", e))?;
        Ok(())
    }

    fn eval_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr, ctx: &EvalCtx) -> XResult<Sequence> {
        use BinaryOp::*;
        if op == Or {
            let l = self.eval_expr(lhs, ctx)?;
            if self.effective_boolean(&l)? {
                return Ok(vec![Item::Bool(true)]);
            }
            let r = self.eval_expr(rhs, ctx)?;
            return Ok(vec![Item::Bool(self.effective_boolean(&r)?)]);
        }
        if op == And {
            let l = self.eval_expr(lhs, ctx)?;
            if !self.effective_boolean(&l)? {
                return Ok(vec![Item::Bool(false)]);
            }
            let r = self.eval_expr(rhs, ctx)?;
            return Ok(vec![Item::Bool(self.effective_boolean(&r)?)]);
        }
        let l = self.eval_expr(lhs, ctx)?;
        let r = self.eval_expr(rhs, ctx)?;
        match op {
            Add | Sub | Mul | Div | Idiv | Mod => {
                if l.is_empty() || r.is_empty() {
                    return Ok(Vec::new());
                }
                let a = l.first().unwrap();
                let b = r.first().unwrap();
                if op == Sub {
                    if let (Some(left), Some(right)) = (temporal_seconds(a), temporal_seconds(b)) {
                        return Ok(vec![Item::Typed(
                            Box::new(Item::Float(left - right)),
                            "xs:dayTimeDuration".into(),
                        )]);
                    }
                }
                if op == Add {
                    if let Some(added) = add_temporal_day_time_duration(a, b)
                        .or_else(|| add_temporal_day_time_duration(b, a))
                    {
                        return Ok(vec![added]);
                    }
                    if let Some(added) = add_date_year_month_duration(a, b)
                        .or_else(|| add_date_year_month_duration(b, a))
                    {
                        return Ok(vec![Item::Typed(
                            Box::new(Item::String(added)),
                            "xs:date".into(),
                        )]);
                    }
                }
                if is_decimal(a) || is_decimal(b) {
                    if let (Some(left), Some(right)) =
                        (decimal_from_item(a), decimal_from_item(b))
                    {
                        return Ok(vec![decimal_arithmetic(op, left, right)?]);
                    }
                }
                if op == Div && matches!((a.untyped(), b.untyped()), (Item::Int(_), Item::Int(_))) {
                    if let (Some(left), Some(right)) =
                        (decimal_from_item(a), decimal_from_item(b))
                    {
                        return Ok(vec![decimal_arithmetic(op, left, right)?]);
                    }
                }
                if self.config.strict_type_checking
                    && !(is_strict_numeric_item(a) && is_strict_numeric_item(b))
                {
                    return Err(XError::new(
                        "XPTY0004",
                        "strict type checking rejects implicit conversion to a numeric type",
                    ));
                }
                let na = numeric_item(a).ok_or_else(|| XError::new("XPTY0004", "arithmetic operand is not numeric"))?;
                let nb = numeric_item(b).ok_or_else(|| XError::new("XPTY0004", "arithmetic operand is not numeric"))?;
                let explicit_float = a.annotation() == Some("xs:float") || b.annotation() == Some("xs:float");
                let explicit_double = a.annotation() == Some("xs:double") || b.annotation() == Some("xs:double");
                let result = match op {
                    Add => add_numbers(na, nb),
                    Sub => {
                        let neg = negate_number(nb.clone());
                        add_numbers(na, (neg, nb.1))
                    }
                    Mul => mul_numbers(na, nb),
                    Div => Item::Float(na.0.as_f64() / nb.0.as_f64()),
                    Idiv => idiv_numbers(na, nb)?,
                    Mod => match (&na.0, &nb.0) {
                        (Item::Int(x), Item::Int(y)) => {
                            if *y == 0 {
                                return Err(XError::new("FOAR0001", "integer modulo by zero"));
                            }
                            Item::Int(x % y)
                        }
                        _ => {
                            let x = na.0.as_f64();
                            let y = nb.0.as_f64();
                            let r = x % y;
                            // XPath's numeric-mod yields positive zero for an
                            // exact division of a nonzero dividend, while -0
                            // itself is preserved.
                            let r = if r == 0.0 && x != 0.0 { 0.0 } else { r };
                            Item::Float(r)
                        }
                    },
                    _ => unreachable!(),
                };
                let result = if matches!(result, Item::Float(_))
                    && (explicit_float || explicit_double)
                {
                    let untyped_float = (a.annotation().is_none() && matches!(a.untyped(), Item::Float(_)))
                        || (b.annotation().is_none() && matches!(b.untyped(), Item::Float(_)));
                    let annotation = if explicit_double || untyped_float {
                        "xs:double"
                    } else {
                        "xs:float"
                    };
                    Item::Typed(Box::new(result), annotation.to_string())
                } else {
                    result
                };
                Ok(vec![result])
            }
            Concat => {
                let allow_json = self.json_implicit_ops();
                let sa = json_joined_string(&l, "", allow_json)
                    .map_err(|e| XError::new("XPTY0004", e))?;
                let sb = json_joined_string(&r, "", allow_json)
                    .map_err(|e| XError::new("XPTY0004", e))?;
                Ok(vec![Item::String(format!("{}{}", sa, sb))])
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                // General comparison: existential over atomized items.
                let la = atomize(&l).map_err(|e| XError::new("XPTY0004", e))?;
                let ra = atomize(&r).map_err(|e| XError::new("XPTY0004", e))?;
                let op_str = match op {
                    Eq => "=",
                    Ne => "!=",
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    Ge => ">=",
                    _ => "=",
                };
                let found = la
                    .iter()
                    .any(|a| ra.iter().any(|b| compare_with_operator(a, b, op_str)));
                Ok(vec![Item::Bool(found)])
            }
            ValueEq | ValueNe | ValueLt | ValueLe | ValueGt | ValueGe => {
                let la = atomize(&l).map_err(|e| XError::new("XPTY0004", e))?;
                let ra = atomize(&r).map_err(|e| XError::new("XPTY0004", e))?;
                if la.is_empty() || ra.is_empty() {
                    return Ok(Vec::new());
                }
                if la.len() > 1 || ra.len() > 1 {
                    return Err(XError::new("XPTY0004", "value comparison requires singleton operands"));
                }
                let op_str = match op {
                    ValueEq => "eq",
                    ValueNe => "ne",
                    ValueLt => "lt",
                    ValueLe => "le",
                    ValueGt => "gt",
                    ValueGe => "ge",
                    _ => "eq",
                };
                Ok(vec![Item::Bool(compare_with_operator(&la[0], &ra[0], op_str))])
            }
            Is => {
                if l.is_empty() || r.is_empty() {
                    return Ok(Vec::new());
                }
                match (&l[0], &r[0]) {
                    (Item::Node(a), Item::Node(b)) => Ok(vec![Item::Bool(a == b)]),
                    _ => Err(XError::new("XPTY0004", "`is` requires nodes")),
                }
            }
            Before | After => {
                if l.is_empty() || r.is_empty() {
                    return Ok(Vec::new());
                }
                match (&l[0], &r[0]) {
                    (Item::Node(a), Item::Node(b)) => {
                        let ord = a.order_key().cmp(&b.order_key());
                        let res = if op == Before {
                            ord == Ordering::Less
                        } else {
                            ord == Ordering::Greater
                        };
                        Ok(vec![Item::Bool(res)])
                    }
                    _ => Err(XError::new("XPTY0004", "document order comparison requires nodes")),
                }
            }
            Union | Intersect | Except => {
                let la = nodes_of(&l);
                let ra = nodes_of(&r);
                let mut out: Vec<NodeRef> = Vec::new();
                match op {
                    Union => {
                        out.extend(la.iter().cloned());
                        out.extend(ra.iter().cloned());
                    }
                    Intersect => {
                        for a in &la {
                            if ra.iter().any(|b| b == a) {
                                out.push(a.clone());
                            }
                        }
                    }
                    Except => {
                        for a in &la {
                            if !ra.iter().any(|b| b == a) {
                                out.push(a.clone());
                            }
                        }
                    }
                    _ => {}
                }
                Ok(sort_dedup_nodes(out.into_iter().map(Item::Node).collect()))
            }
            And | Or => unreachable!(),
        }
    }

    // -----------------------------------------------------------------
    // Path evaluation
    // -----------------------------------------------------------------

    fn eval_path(&mut self, base: &PathBase, steps: &[Step], ctx: &EvalCtx) -> XResult<Sequence> {
        let mut current: Sequence = match base {
            PathBase::Context => match ctx.context_item() {
                Some(it) => vec![it.clone()],
                None if steps.first().is_some_and(|step| step.axis == Axis::SelfAxis) => {
                    return Err(XError::new(
                        "XPDY0002",
                        "context item is absent for a context-based path",
                    ));
                }
                None => Vec::new(),
            },
            PathBase::Root => {
                let mut out = Vec::new();
                if let Some(item) = ctx.context_item() {
                    match item {
                        Item::Node(n) => out.push(Item::Node(n.root())),
                        other => out.push(other.clone()),
                    }
                }
                out
            }
            PathBase::Expr(e) => self.eval_expr(e, ctx)?,
        };
        for step in steps {
            let mut next: Vec<Item> = Vec::new();
            if let Some(expr) = &step.expr {
                // General step expression: evaluate it with each item as the
                // context item and concatenate the results.
                let size = current.len();
                for (i, item) in current.iter().enumerate() {
                    let c = ctx.with_focus(item.clone(), i + 1, size);
                    next.extend(self.eval_expr(expr, &c)?);
                }
            } else {
                for item in current.iter() {
                    let axis_candidates = match item {
                        Item::Node(n) => {
                            let nodes = axis_nodes(n, step.axis);
                            nodes
                                .into_iter()
                                .filter(|cand| node_test_matches(cand, &step.test, step.axis))
                                .map(Item::Node)
                                .collect::<Sequence>()
                        }
                        other => json_step_candidates(std::slice::from_ref(other), step),
                    };
                    let filtered = if step.predicates.is_empty() {
                        axis_candidates
                    } else {
                        self.apply_predicates(axis_candidates, &step.predicates, ctx)?
                    };
                    next.extend(filtered);
                }
            }
            current = if next.iter().all(|i| i.is_node()) && !next.is_empty() {
                sort_dedup_nodes(next)
            } else {
                next
            };
        }
        Ok(current)
    }

    fn apply_predicates(&mut self, mut seq: Sequence, predicates: &[Expr], ctx: &EvalCtx) -> XResult<Sequence> {
        for pred in predicates {
            let size = seq.len();
            let mut kept = Vec::new();
            for (i, item) in seq.into_iter().enumerate() {
                let c = ctx.with_focus(item.clone(), i + 1, size);
                let res = self.eval_expr(pred, &c)?;
                let keep = if res.len() == 1 {
                    match &res[0] {
                        Item::Int(n) => *n == (i as i64 + 1),
                        Item::Float(f) => *f == (i as f64 + 1.0),
                        _ => self.effective_boolean(&res)?,
                    }
                } else {
                    self.effective_boolean(&res)?
                };
                if keep {
                    kept.push(item);
                }
            }
            seq = kept;
        }
        Ok(seq)
    }

    // -----------------------------------------------------------------
    // FLWOR and quantified expressions
    // -----------------------------------------------------------------

    #[allow(clippy::type_complexity)]
    fn eval_flwor(&mut self, clauses: &[FlworClause], return_expr: &Expr, ctx: &EvalCtx) -> XResult<Sequence> {
        #[derive(Clone)]
        struct Tuple {
            vars: Vec<HashMap<String, Sequence>>,
        }
        impl Tuple {
            fn as_ctx(&self, base: &EvalCtx) -> EvalCtx {
                EvalCtx {
                    focus: base.focus.clone(),
                    vars: self.vars.clone(),
                }
            }
        }
        let mut tuples = vec![Tuple {
            vars: ctx.vars.clone(),
        }];
        for clause in clauses {
            match clause {
                FlworClause::For { bindings } => {
                    for binding in bindings {
                        let mut next = Vec::new();
                        for tuple in &tuples {
                            let c = tuple.as_ctx(ctx);
                            let seq = self.eval_expr(&binding.expr, &c)?;
                            if let Some(window) = &binding.window {
                                let mut starts = Vec::new();
                                for index in 0..seq.len() {
                                    let mut frame = HashMap::new();
                                    if let Some(item_var) = &window.start_item {
                                        frame.insert(item_var.clone(), vec![seq[index].clone()]);
                                    }
                                    if let Some(at) = &window.start_at {
                                        frame.insert(at.clone(), vec![Item::Int(index as i64 + 1)]);
                                    }
                                    if let Some(previous) = &window.start_previous {
                                        frame.insert(previous.clone(), if index > 0 { vec![seq[index - 1].clone()] } else { Vec::new() });
                                    }
                                    if let Some(next_var) = &window.start_next {
                                        frame.insert(next_var.clone(), seq.get(index + 1).cloned().into_iter().collect());
                                    }
                                    let mut trial_vars = tuple.vars.clone();
                                    trial_vars.push(frame);
                                    let trial = EvalCtx {
                                        focus: c.focus.clone(),
                                        vars: trial_vars,
                                    };
                                    let result = self.eval_expr(&window.start_when, &trial)?;
                                    if self.effective_boolean(&result)? {
                                        starts.push(index);
                                    }
                                }
                                let mut windows: Vec<(usize, usize)> = Vec::new();
                                let mut index = 0usize;
                                while index < seq.len() {
                                    if !starts.contains(&index) {
                                        index += 1;
                                        continue;
                                    }
                                    let start = index;
                                    let mut last = if window.end_when.is_some() {
                                        seq.len().saturating_sub(1)
                                    } else {
                                        start
                                    };
                                    if let Some(end_when) = &window.end_when {
                                        for end in start..seq.len() {
                                            let mut frame = HashMap::new();
                                            frame.insert(binding.name.clone(), seq[start..=end].to_vec());
                                            if let Some(item_var) = &window.start_item {
                                                frame.insert(item_var.clone(), vec![seq[start].clone()]);
                                            }
                                            if let Some(at) = &window.start_at {
                                                frame.insert(at.clone(), vec![Item::Int(start as i64 + 1)]);
                                            }
                                            if let Some(previous) = &window.start_previous {
                                                frame.insert(previous.clone(), if start > 0 { vec![seq[start - 1].clone()] } else { Vec::new() });
                                            }
                                            if let Some(next_var) = &window.start_next {
                                                frame.insert(next_var.clone(), seq.get(start + 1).cloned().into_iter().collect());
                                            }
                                            if let Some(item_var) = &window.end_item {
                                                frame.insert(item_var.clone(), vec![seq[end].clone()]);
                                            }
                                            if let Some(at) = &window.end_at {
                                                frame.insert(at.clone(), vec![Item::Int(end as i64 + 1)]);
                                            }
                                            if let Some(previous) = &window.end_previous {
                                                frame.insert(previous.clone(), if end > 0 { vec![seq[end - 1].clone()] } else { Vec::new() });
                                            }
                                            if let Some(next_var) = &window.end_next {
                                                frame.insert(next_var.clone(), seq.get(end + 1).cloned().into_iter().collect());
                                            }
                                            let mut trial_vars = tuple.vars.clone();
                                            trial_vars.push(frame);
                                            let trial = EvalCtx {
                                                focus: c.focus.clone(),
                                                vars: trial_vars,
                                            };
                                            let result = self.eval_expr(end_when, &trial)?;
                                            if self.effective_boolean(&result)? {
                                                last = end;
                                                break;
                                            }
                                        }
                                    }
                                    windows.push((start, last));
                                    index = if window.sliding { index + 1 } else { last + 1 };
                                }
                                for (start, last) in windows {
                                    let mut frame = HashMap::new();
                                    frame.insert(binding.name.clone(), seq[start..=last].to_vec());
                                    if let Some(item_var) = &window.start_item {
                                        frame.insert(item_var.clone(), vec![seq[start].clone()]);
                                    }
                                    if let Some(at) = &window.start_at {
                                        frame.insert(at.clone(), vec![Item::Int(start as i64 + 1)]);
                                    }
                                    if let Some(previous) = &window.start_previous {
                                        frame.insert(previous.clone(), if start > 0 { vec![seq[start - 1].clone()] } else { Vec::new() });
                                    }
                                    if let Some(next_var) = &window.start_next {
                                        frame.insert(next_var.clone(), seq.get(start + 1).cloned().into_iter().collect());
                                    }
                                    if let Some(item_var) = &window.end_item {
                                        frame.insert(item_var.clone(), vec![seq[last].clone()]);
                                    }
                                    if let Some(at) = &window.end_at {
                                        frame.insert(at.clone(), vec![Item::Int(last as i64 + 1)]);
                                    }
                                    if let Some(previous) = &window.end_previous {
                                        frame.insert(previous.clone(), if last > 0 { vec![seq[last - 1].clone()] } else { Vec::new() });
                                    }
                                    if let Some(next_var) = &window.end_next {
                                        frame.insert(next_var.clone(), seq.get(last + 1).cloned().into_iter().collect());
                                    }
                                    let mut vars = tuple.vars.clone();
                                    vars.push(frame);
                                    next.push(Tuple { vars });
                                }
                            }
                            if binding.window.is_none() {
                            if seq.is_empty() {
                                if binding.allowing_empty {
                                    let mut frame = HashMap::new();
                                    frame.insert(binding.name.clone(), Vec::new());
                                    if let Some(at) = &binding.at {
                                        frame.insert(at.clone(), vec![Item::Int(0)]);
                                    }
                                    let mut vars = tuple.vars.clone();
                                    vars.push(frame);
                                    next.push(Tuple { vars });
                                }
                                continue;
                            }
                            for (i, item) in seq.into_iter().enumerate() {
                                let mut frame = HashMap::new();
                                frame.insert(binding.name.clone(), vec![item]);
                                if let Some(at) = &binding.at {
                                    frame.insert(at.clone(), vec![Item::Int(i as i64 + 1)]);
                                }
                                let mut vars = tuple.vars.clone();
                                vars.push(frame);
                                next.push(Tuple { vars });
                            }
                            }
                        }
                        tuples = next;
                    }
                }
                FlworClause::ForPattern { pattern, expr } => {
                    let pat = crate::pattern::parse_pattern(pattern)
                        .map_err(|e| XError::new("XPST0003", e))?;
                    let mut next = Vec::new();
                    for tuple in &tuples {
                        let c = tuple.as_ctx(ctx);
                        let seq = self.eval_expr(expr, &c)?;
                        for item in seq {
                            let Item::Node(node) = item else {
                                continue;
                            };
                            let outcome = crate::pattern::run_pattern(self, &pat, &node, &c)?;
                            if outcome.vars.is_empty() && outcome.events.is_empty() {
                                continue;
                            }
                            let mut frame = HashMap::new();
                            for (name, value) in outcome.vars {
                                frame.insert(name, value);
                            }
                            let mut vars = tuple.vars.clone();
                            vars.push(frame);
                            next.push(Tuple { vars });
                        }
                    }
                    tuples = next;
                }
                FlworClause::Let { bindings } => {
                    for (name, expr) in bindings {
                        for tuple in tuples.iter_mut() {
                            let c = tuple.as_ctx(ctx);
                            let val = self.eval_expr(expr, &c)?;
                            let mut frame = HashMap::new();
                            frame.insert(name.clone(), val);
                            tuple.vars.push(frame);
                        }
                    }
                }
                FlworClause::LetPattern { pattern, expr } => {
                    let pat = crate::pattern::parse_pattern(pattern)
                        .map_err(|e| XError::new("XPST0003", e))?;
                    for tuple in tuples.iter_mut() {
                        let c = tuple.as_ctx(ctx);
                        let seq = self.eval_expr(expr, &c)?;
                        let mut frame = HashMap::new();
                        for item in seq {
                            let Item::Node(node) = item else {
                                continue;
                            };
                            let outcome = crate::pattern::run_pattern(self, &pat, &node, &c)?;
                            if outcome.vars.is_empty() && outcome.events.is_empty() {
                                continue;
                            }
                            for (name, value) in outcome.vars {
                                frame.insert(name, value);
                            }
                            break;
                        }
                        tuple.vars.push(frame);
                    }
                }
                FlworClause::Where(expr) => {
                    let mut next = Vec::new();
                    for tuple in tuples {
                        let c = tuple.as_ctx(ctx);
                        let res = self.eval_expr(expr, &c)?;
                        if self.effective_boolean(&res)? {
                            next.push(tuple);
                        }
                    }
                    tuples = next;
                }
                FlworClause::GroupBy(specs) => {
                    let base_frames = ctx.vars.len();
                    struct Group {
                        keys: Vec<Sequence>,
                        tuples: Vec<Tuple>,
                    }
                    let mut groups: Vec<Group> = Vec::new();
                    for tuple in tuples {
                        let c = tuple.as_ctx(ctx);
                        let mut keys = Vec::with_capacity(specs.len());
                        for spec in specs {
                            let value = self.eval_expr(&spec.expr, &c)?;
                            // Grouping compares atomized key sequences.
                            keys.push(atomize(&value).unwrap_or(value));
                        }
                        let found = groups.iter().position(|group| {
                            group.keys.len() == keys.len()
                                && group
                                    .keys
                                    .iter()
                                    .zip(&keys)
                                    .all(|(a, b)| deep_equal_sequences(a, b))
                        });
                        if let Some(idx) = found {
                            groups[idx].tuples.push(tuple);
                        } else {
                            groups.push(Group {
                                keys,
                                tuples: vec![tuple],
                            });
                        }
                    }
                    let mut grouped = Vec::with_capacity(groups.len());
                    for group in groups {
                        let mut merged: HashMap<String, Sequence> = HashMap::new();
                        for tuple in &group.tuples {
                            for frame in tuple.vars.iter().skip(base_frames) {
                                for (name, value) in frame {
                                    merged
                                        .entry(name.clone())
                                        .or_default()
                                        .extend(value.clone());
                                }
                            }
                        }
                        for (spec, key) in specs.iter().zip(&group.keys) {
                            merged.insert(spec.name.clone(), key.clone());
                        }
                        let mut vars = ctx.vars.clone();
                        vars.push(merged);
                        grouped.push(Tuple { vars });
                    }
                    tuples = grouped;
                }
                FlworClause::OrderBy(specs) => {
                    // Precompute sort keys for all tuples.
                    let mut keyed: Vec<(Vec<(Option<Item>, bool, bool)>, Tuple)> = Vec::new();
                    for tuple in tuples {
                        let c = tuple.as_ctx(ctx);
                        let mut keys = Vec::new();
                        for spec in specs {
                            let v = self.eval_expr(&spec.expr, &c)?;
                            keys.push((v.into_iter().next(), spec.descending, spec.empty_greatest));
                        }
                        keyed.push((keys, tuple));
                    }
                    keyed.sort_by(|a, b| {
                        for ((ka, desc, eg), (kb, _, _)) in a.0.iter().zip(b.0.iter()) {
                            let ord = match (ka, kb) {
                                (None, None) => Ordering::Equal,
                                (None, Some(_)) => if *eg { Ordering::Greater } else { Ordering::Less },
                                (Some(_), None) => if *eg { Ordering::Less } else { Ordering::Greater },
                                (Some(x), Some(y)) => compare_items(x, y),
                            };
                            let ord = if *desc { ord.reverse() } else { ord };
                            if ord != Ordering::Equal {
                                return ord;
                            }
                        }
                        Ordering::Equal
                    });
                    tuples = keyed.into_iter().map(|(_, t)| t).collect();
                }
                FlworClause::Count(name) => {
                    for (i, tuple) in tuples.iter_mut().enumerate() {
                        let mut frame = HashMap::new();
                        frame.insert(name.clone(), vec![Item::Int(i as i64 + 1)]);
                        tuple.vars.push(frame);
                    }
                }
            }
        }
        let mut out = Vec::new();
        for tuple in tuples {
            let c = tuple.as_ctx(ctx);
            out.extend(self.eval_expr(return_expr, &c)?);
        }
        Ok(out)
    }

    fn eval_quantified(
        &mut self,
        every: bool,
        bindings: &[ForBinding],
        satisfies: &Expr,
        ctx: &EvalCtx,
        index: usize,
    ) -> XResult<bool> {
        if index >= bindings.len() {
            let res = self.eval_expr(satisfies, ctx)?;
            return self.effective_boolean(&res);
        }
        let binding = &bindings[index];
        let seq = self.eval_expr(&binding.expr, ctx)?;
        if seq.is_empty() {
            return Ok(every);
        }
        for item in seq {
            let c = ctx.push_var(&binding.name, vec![item]);
            let val = self.eval_quantified(every, bindings, satisfies, &c, index + 1)?;
            if every && !val {
                return Ok(false);
            }
            if !every && val {
                return Ok(true);
            }
        }
        Ok(every)
    }

    // -----------------------------------------------------------------
    // Function calls, lookups and constructors
    // -----------------------------------------------------------------

    pub fn call_function(&mut self, name: &str, args: Vec<Sequence>, ctx: &EvalCtx) -> XResult<Sequence> {
        let canonical = normalize_function_name(name);
        if let Some(f) = self.functions.get(&canonical).cloned() {
            return self.call_declared_function(&f, args, ctx);
        }
        call_builtin(self, &canonical, args, ctx)
    }

    pub fn call_declared_function(&mut self, f: &FunctionDecl, args: Vec<Sequence>, _ctx: &EvalCtx) -> XResult<Sequence> {
        if args.len() > f.params.len() {
            return Err(XError::new(
                "XPST0017",
                format!("function {} called with too many arguments", f.name),
            ));
        }
        let mut frame = HashMap::new();
        for (i, p) in f.params.iter().enumerate() {
            let v = if i < args.len() {
                args[i].clone()
            } else if let Some(def) = &p.default {
                self.eval_expr(def, &EvalCtx::new(None))?
            } else {
                return Err(XError::new(
                    "XPST0017",
                    format!("function {} is missing argument ${}", f.name, p.name),
                ));
            };
            frame.insert(p.name.clone(), v);
        }
        let new_ctx = EvalCtx {
            focus: None,
            vars: vec![frame],
        };
        let base_log = self.assignment_log.len();
        let result = self.eval_expr(&f.body, &new_ctx)?;
        if result.is_empty()
            && self.module_functions.contains(&f.name)
            && self.assignment_log.len() > base_log
        {
            // Xidel's module functions return the value of a trailing
            // assignment while also logging the assignment.
            if let Some((_, last)) = self.assignment_log.last().cloned() {
                return Ok(last);
            }
        }
        Ok(result)
    }

    pub fn call_function_value(&mut self, f: &FunctionValue, args: Vec<Sequence>, ctx: &EvalCtx) -> XResult<Sequence> {
        match &f.kind {
            FunctionKind::Named(name) => self.call_function(name, args, ctx),
            FunctionKind::Closure { params, body, captured } => {
                if args.len() > params.len() {
                    return Err(XError::new("XPTY0004", "too many arguments for function item"));
                }
                let mut frame = HashMap::new();
                for (i, p) in params.iter().enumerate() {
                    let v = if i < args.len() {
                        args[i].clone()
                    } else if let Some(def) = &p.default {
                        self.eval_expr(def, &EvalCtx::new(None))?
                    } else {
                        return Err(XError::new(
                            "XPTY0004",
                            format!("function item is missing argument ${}", p.name),
                        ));
                    };
                    frame.insert(p.name.clone(), v);
                }
                let mut vars = captured.clone();
                vars.push(frame);
                let new_ctx = EvalCtx {
                    focus: None,
                    vars,
                };
                self.eval_expr(body, &new_ctx)
            }
        }
    }

    fn eval_dynamic_call(&mut self, base_seq: Sequence, arg_vals: Vec<Sequence>, ctx: &EvalCtx) -> XResult<Sequence> {
        let mut out = Vec::new();
        for base in base_seq {
            match base {
                Item::Object(props) => {
                    if let Some(arg) = arg_vals.first() {
                        let keys = atomize(arg).unwrap_or_default();
                        for k in keys {
                            let key = k.string_value();
                            if let Some(v) = object_get(&props, &key) {
                                out.extend(v.clone());
                            }
                        }
                    }
                }
                Item::Array(members) => {
                    if arg_vals.is_empty() {
                        // Calling an array with no arguments (Xidel extension,
                        // e.g. `$json()`) yields all its members.
                        for m in members {
                            out.extend(m);
                        }
                    } else if let Some(arg) = arg_vals.first() {
                        let keys = atomize(arg).unwrap_or_default();
                        for k in keys {
                            if let Some(i) = k.to_i64() {
                                if i >= 1 && (i as usize) <= members.len() {
                                    out.extend(members[i as usize - 1].clone());
                                }
                            } else if let Some(v) = object_get_from_array(&members, &k.string_value()) {
                                out.extend(v);
                            }
                        }
                    }
                }
                Item::Function(f) => {
                    out.extend(self.call_function_value(&f, arg_vals.clone(), ctx)?);
                }
                other => {
                    // Xidel allows calling values; string/number have no properties.
                    let _ = other;
                }
            }
        }
        Ok(out)
    }

    fn eval_lookup_ref(&mut self, base_seq: &[Item], key: &LookupKey, ctx: &EvalCtx) -> XResult<Sequence> {
        let mut out = Vec::new();
        for base in base_seq {
            match key {
                LookupKey::Wildcard => match base {
                    Item::Object(props) => {
                        for (_, v) in props {
                            out.extend(v.clone());
                        }
                    }
                    Item::Array(members) => {
                        for m in members {
                            out.extend(m.clone());
                        }
                    }
                    _ => {}
                },
                LookupKey::Name(name) => {
                    lookup_key_into(base, &LookupKey::Name(name.clone()), &mut out);
                }
                LookupKey::Integer(i) => {
                    lookup_key_into(base, &LookupKey::Integer(*i), &mut out);
                }
                LookupKey::Key(expr) => {
                    let c = ctx.with_item(base.clone());
                    let keys_seq = self.eval_expr(expr, &c)?;
                    let keys = atomize(&keys_seq).unwrap_or_default();
                    for k in keys {
                        let lk = match &k {
                            Item::Int(i) => LookupKey::Integer(*i),
                            Item::Float(f) => LookupKey::Integer(*f as i64),
                            _ => LookupKey::Name(k.string_value()),
                        };
                        lookup_key_into(base, &lk, &mut out);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Lookup evaluator that consumes the base sequence. JSON arrays/objects
    /// can be very large; cloning the selected array and then cloning every
    /// member again is unnecessary when the base is already an owned temporary.
    fn eval_lookup(&mut self, base_seq: Sequence, key: &LookupKey, ctx: &EvalCtx) -> XResult<Sequence> {
        if matches!(key, LookupKey::Key(_)) {
            return self.eval_lookup_ref(&base_seq, key, ctx);
        }
        let mut out = Vec::new();
        for base in base_seq {
            match key {
                LookupKey::Wildcard => match base {
                    Item::Object(props) => {
                        for (_, value) in props {
                            out.extend(value);
                        }
                    }
                    Item::Array(members) => {
                        for member in members {
                            out.extend(member);
                        }
                    }
                    _ => {}
                },
                LookupKey::Name(_) | LookupKey::Integer(_) => {
                    lookup_owned(base, key, &mut out);
                }
                LookupKey::Key(_) => unreachable!(),
            }
        }
        Ok(out)
    }

    fn eval_constructor(&mut self, ctor: &NodeCtor, ctx: &EvalCtx) -> XResult<Sequence> {
        match ctor {
            NodeCtor::Element { name, attrs, children } => {
                let mut attr_values: Vec<(String, String)> = Vec::new();
                for a in attrs {
                    let v = self.eval_expr(&a.value, ctx)?;
                    let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                    attr_values.push((a.name.clone(), s));
                }
                let mut content_nodes: Vec<Item> = Vec::new();
                for child in children {
                    let seq = self.eval_expr(child, ctx)?;
                    content_nodes.extend(self.element_content_items(seq)?);
                }
                let node = self.make_element(name, attr_values, content_nodes)?;
                Ok(vec![Item::Node(node)])
            }
            NodeCtor::ComputedElement { name, name_static, body } => {
                let mut attrs = Vec::new();
                let mut items = Vec::new();
                if let Some(expr) = name {
                    let nv = self.eval_expr(expr, ctx)?;
                    // XPath computed element syntax `element {name} {content}`.
                    let _ = nv;
                }
                let _ = name_static;
                // The general computed element form is `element NAME { body }`,
                // which the parser stores with a static name.
                let seq = self.eval_expr(body, ctx)?;
                // Split attribute nodes from content.
                for it in seq {
                    if let Item::Node(n) = &it {
                        if n.is_attribute() {
                            attrs.push((n.name(), n.string_value()));
                            continue;
                        }
                    }
                    items.push(it);
                }
                let ename = name_static.clone().unwrap_or_default();
                if ename.is_empty() {
                    return Err(XError::new("XPST0003", "computed element requires a name"));
                }
                let node = self.make_element(&ename, attrs, items)?;
                Ok(vec![Item::Node(node)])
            }
            NodeCtor::Attribute { name, value } => {
                let v = self.eval_expr(value, ctx)?;
                let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                Ok(vec![Item::Node(make_attribute_node(name, &s)?)])
            }
            NodeCtor::ComputedAttribute { name, value } => {
                let nv = self.eval_expr(name, ctx)?;
                let n = nv.first().map(|i| i.string_value()).unwrap_or_default();
                let v = self.eval_expr(value, ctx)?;
                let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                Ok(vec![Item::Node(make_attribute_node(&n, &s)?)])
            }
            NodeCtor::Text(body) => {
                let v = self.eval_expr(body, ctx)?;
                let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                if s.is_empty() {
                    return Ok(Vec::new());
                }
                let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
                let root = doc.root;
                let id = doc.append_text(root, &s);
                let _ = id;
                // Use a tiny document whose root element holds the text; text
                // nodes cannot be document roots in the serializer.
                let mut d2 = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
                let holder = d2.push_node(NodeKindTag::Element, "_text", "");
                let text_id = d2.append_text(holder, &s);
                d2.append_child(d2.root, holder);
                d2.finalize_order();
                let frozen = d2.freeze();
                let nr = NodeRef {
                    doc: frozen,
                    id: text_id,
                    attr: None,
                };
                Ok(vec![Item::Node(nr)])
            }
            NodeCtor::Comment(body) => {
                let v = self.eval_expr(body, ctx)?;
                let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                if s.contains("--") || s.ends_with('-') {
                    return Err(XError::new(
                        "XQDY0072",
                        "constructed comment must not contain `--` or end with `-`",
                    ));
                }
                let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
                let holder = doc.push_node(NodeKindTag::Element, "_comment", "");
                let id = doc.push_node(NodeKindTag::Comment, "#comment", &s);
                doc.append_child(holder, id);
                doc.append_child(doc.root, holder);
                doc.finalize_order();
                let frozen = doc.freeze();
                Ok(vec![Item::Node(NodeRef { doc: frozen, id, attr: None })])
            }
            NodeCtor::ProcessingInstruction { target, target_expr, value } => {
                let title = if let Some(t) = target {
                    t.clone()
                } else if let Some(te) = target_expr {
                    let s = self.eval_expr(te, ctx)?;
                    s.first().map(|i| i.string_value()).unwrap_or_default()
                } else {
                    String::new()
                };
                if !crate::dom::is_valid_xml_name(&title)
                    || title.eq_ignore_ascii_case("xml")
                {
                    return Err(XError::new(
                        "XQDY0041",
                        "invalid processing-instruction target",
                    ));
                }
                let v = self.eval_expr(value, ctx)?;
                let s = atomize(&v).unwrap_or_default().iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" ");
                if s.contains("?>") {
                    return Err(XError::new(
                        "XQDY0026",
                        "processing-instruction content must not contain `?>`",
                    ));
                }
                let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
                let holder = doc.push_node(NodeKindTag::Element, "_pi", "");
                let id = doc.push_node(NodeKindTag::ProcessingInstruction, &title, &s);
                doc.append_child(holder, id);
                doc.append_child(doc.root, holder);
                doc.finalize_order();
                let frozen = doc.freeze();
                Ok(vec![Item::Node(NodeRef { doc: frozen, id, attr: None })])
            }
            NodeCtor::Document(body) => {
                let seq = self.eval_expr(body, ctx)?;
                let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
                let root = doc.root;
                for item in &seq {
                    self.append_constructed(&mut doc, root, item)?;
                }
                doc.finalize_order();
                let frozen = doc.freeze();
                Ok(vec![Item::Node(NodeRef::document(frozen))])
            }
        }
    }

    fn element_content_items(&mut self, seq: Sequence) -> XResult<Vec<Item>> {
        // Attribute nodes are content errors here; flatten document nodes.
        let mut out = Vec::new();
        for it in seq {
            match &it {
                Item::Node(n) if n.is_attribute() => {
                    out.push(it);
                }
                Item::Node(n) if n.is_document() => {
                    for c in n.children() {
                        out.push(Item::Node(c));
                    }
                }
                _ => out.push(it),
            }
        }
        Ok(out)
    }

    fn make_element(&mut self, name: &str, attrs: Vec<(String, String)>, items: Vec<Item>) -> XResult<NodeRef> {
        let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
        let (qname, namespace_uri) = decode_expanded_name(name);
        if !crate::dom::is_valid_xml_name(&qname) {
            return Err(XError::new("XQDY0074", "invalid constructed element name"));
        }
        let elem = doc.push_node(NodeKindTag::Element, &qname, "");
        let (prefix, _) = crate::dom::split_qname(&qname);
        if let Some(prefix) = prefix {
            doc.nodes[elem].prefix = Some(prefix);
        }
        if let Some(uri) = &namespace_uri {
            doc.nodes[elem].namespace = Some(uri.clone());
        }
        let mut attrs = attrs;
        // Attribute nodes passed as children become attributes.
        let mut content: Vec<Item> = Vec::new();
        for it in items {
            if let Item::Node(n) = &it {
                if n.is_attribute() {
                    attrs.push((n.name(), n.string_value()));
                    continue;
                }
            }
            content.push(it);
        }
        // Ensure namespace declarations exist for names that were resolved
        // through the query's static context.
        if let Some(uri) = &namespace_uri {
            let (prefix, _) = crate::dom::split_qname(&qname);
            let declaration = match prefix {
                Some(prefix) => format!("xmlns:{}", prefix),
                None => "xmlns".to_string(),
            };
            if !attrs.iter().any(|(k, _)| k == &declaration) {
                attrs.push((declaration, uri.clone()));
            }
        }
        for (k, v) in attrs {
            let (attr_name, attr_ns) = decode_expanded_name(&k);
            if !crate::dom::is_valid_xml_name(&attr_name) {
                return Err(XError::new("XQDY0074", "invalid constructed attribute name"));
            }
            let idx = doc.add_attribute(elem, &attr_name, &v);
            if let Some(uri) = attr_ns {
                doc.attrs[idx].namespace = Some(uri);
            }
        }
        // Add content, inserting spaces between adjacent atomic values.
        let mut prev_atomic = false;
        for it in content {
            match &it {
                Item::Node(n) if n.is_element() || n.is_text() || n.is_comment() || n.is_pi() || n.is_document() => {
                    if n.is_document() {
                        for c in n.children() {
                            crate::dom::clone_node_into(&c, &mut doc, elem);
                        }
                    } else {
                        crate::dom::clone_node_into(n, &mut doc, elem);
                    }
                    prev_atomic = false;
                }
                Item::Node(n) if n.is_attribute() => {}
                other => {
                    if prev_atomic {
                        doc.append_text(elem, " ");
                    }
                    doc.append_text(elem, &other.string_value());
                    prev_atomic = true;
                }
            }
        }
        doc.append_child(doc.root, elem);
        doc.synthetic = true;
        doc.finalize_order();
        let frozen = doc.freeze();
        Ok(NodeRef {
            doc: frozen,
            id: elem,
            attr: None,
        })
    }

    fn append_constructed(&mut self, doc: &mut crate::dom::Document, parent: usize, item: &Item) -> XResult<()> {
        match item {
            Item::Node(n) if n.is_attribute() => Ok(()),
            Item::Node(n) => {
                crate::dom::clone_node_into(n, doc, parent);
                Ok(())
            }
            other => {
                doc.append_text(parent, &other.string_value());
                Ok(())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers used by the evaluator
// ---------------------------------------------------------------------------

pub fn normalize_function_name(name: &str) -> String {
    name.to_string()
}

pub fn compare_items_pub(a: &Item, b: &Item) -> Ordering {
    crate::value::compare_items(a, b)
}

fn datetime_seconds(item: &Item) -> Option<f64> {
    let text = item.string_value();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text.trim()) {
        return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 / 1_000_000_000.0);
    }
    chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .map(|dt| dt.and_utc().timestamp() as f64 + dt.and_utc().timestamp_subsec_nanos() as f64 / 1_000_000_000.0)
}

fn temporal_seconds(item: &Item) -> Option<f64> {
    match item.annotation() {
        Some("xs:date") => {
            let date = chrono::NaiveDate::parse_from_str(item.string_value().trim(), "%Y-%m-%d").ok()?;
            Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp() as f64)
        }
        Some("xs:dateTime") => datetime_seconds(item),
        Some("xs:dayTimeDuration") | Some("xs:yearMonthDuration") | Some("xs:duration") | Some("xs:time") => None,
        _ => datetime_seconds(item),
    }
}

fn add_temporal_day_time_duration(temporal: &Item, duration: &Item) -> Option<Item> {
    if duration.annotation() != Some("xs:dayTimeDuration") {
        return None;
    }
    let seconds = duration.untyped().to_number()?;
    let millis = (seconds * 1000.0).round() as i64;
    match temporal.annotation() {
        Some("xs:date") => {
            let date = chrono::NaiveDate::parse_from_str(temporal.string_value().trim(), "%Y-%m-%d").ok()?;
            let result = date.and_hms_opt(0, 0, 0)? + chrono::Duration::milliseconds(millis);
            Some(Item::Typed(
                Box::new(Item::String(result.date().format("%Y-%m-%d").to_string())),
                "xs:date".into(),
            ))
        }
        Some("xs:dateTime") => {
            let text = temporal.string_value();
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text.trim()) {
                let result = dt + chrono::Duration::milliseconds(millis);
                Some(Item::Typed(
                    Box::new(Item::String(result.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))),
                    "xs:dateTime".into(),
                ))
            } else {
                let dt = chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M:%S%.f").ok()?;
                let result = dt + chrono::Duration::milliseconds(millis);
                Some(Item::Typed(
                    Box::new(Item::String(result.format("%Y-%m-%dT%H:%M:%S%.f").to_string())),
                    "xs:dateTime".into(),
                ))
            }
        }
        _ => None,
    }
}

pub fn numeric_item(item: &Item) -> Option<(Item, bool)> {
    // Returns normalized numeric item and whether it is integral.
    if is_decimal(item) {
        return Some((item.clone(), false));
    }
    let item = item.untyped();
    match item {
        Item::Int(i) => Some((Item::Int(*i), true)),
        Item::Float(f) => Some((Item::Float(*f), f.fract() == 0.0 && f.is_finite())),
        Item::Bool(b) => Some((Item::Float(if *b { 1.0 } else { 0.0 }), false)),
        Item::String(s) => {
            // Untyped atomic/string operands are cast to xs:double, which
            // preserves negative zero and INF/NaN exactly as Xidel expects.
            parse_xpath_number(s).map(|f| (Item::Float(f), f.fract() == 0.0 && f.is_finite()))
        }
        Item::Node(n) => {
            parse_xpath_number(&n.string_value()).map(|f| (Item::Float(f), f.fract() == 0.0 && f.is_finite()))
        }
        _ => None,
    }
}

fn is_strict_numeric_item(item: &Item) -> bool {
    matches!(item.untyped(), Item::Int(_) | Item::Float(_))
}

fn add_date_year_month_duration(date: &Item, duration: &Item) -> Option<String> {
    if date.annotation() != Some("xs:date")
        || duration.annotation() != Some("xs:yearMonthDuration")
    {
        return None;
    }
    use chrono::Datelike;
    let parsed = chrono::NaiveDate::parse_from_str(date.string_value().trim(), "%Y-%m-%d").ok()?;
    let mut text = duration.string_value();
    text = text.trim().to_string();
    let sign = if let Some(rest) = text.strip_prefix('-') {
        text = rest.to_string();
        -1i64
    } else {
        if let Some(rest) = text.strip_prefix('+') {
            text = rest.to_string();
        }
        1i64
    };
    text = text.strip_prefix('P')?.to_string();
    let mut months = 0i64;
    let mut number = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
        } else if ch == 'Y' {
            months += number.parse::<i64>().ok()? * 12;
            number.clear();
        } else if ch == 'M' {
            months += number.parse::<i64>().ok()?;
            number.clear();
        } else {
            return None;
        }
    }
    if !number.is_empty() {
        return None;
    }
    let total = parsed.year() as i64 * 12 + (parsed.month0() as i64) + sign * months;
    if total < 0 {
        return None;
    }
    let year = (total / 12) as i32;
    let month = (total % 12 + 1) as u32;
    let next = if month == 12 {
        chrono::NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        chrono::NaiveDate::from_ymd_opt(year, month + 1, 1)?
    };
    let last_day = (next - chrono::Days::new(1)).day();
    let result = chrono::NaiveDate::from_ymd_opt(year, month, parsed.day().min(last_day))?;
    Some(result.format("%Y-%m-%d").to_string())
}

fn error_qname(code: &str) -> String {
    if code.contains(':') {
        code.to_string()
    } else {
        format!("err:{}", code)
    }
}

fn error_test_matches(test: &ErrorTest, code: &str) -> bool {
    match test {
        ErrorTest::Wildcard => true,
        ErrorTest::Name(pattern) => {
            pattern == code
                || pattern == &error_qname(code)
                || pattern
                    .strip_prefix("err:")
                    .map(|local| local == code || local == error_qname(code))
                    .unwrap_or(false)
        }
    }
}

fn error_variables(error: &XError) -> HashMap<String, Sequence> {
    const NS: &str = "http://www.w3.org/2005/xqt-errors";
    let code = error_qname(&error.code);
    let mut frame = HashMap::new();
    for (local, value) in [
        ("code", code),
        ("description", error.message.clone()),
    ] {
        let item = vec![Item::String(value)];
        frame.insert(format!("err:{}", local), item.clone());
        frame.insert(format!("Q{{{}}}{}", NS, local), item);
    }
    frame
}

fn idiv_numbers(a: (Item, bool), b: (Item, bool)) -> XResult<Item> {
    if let (Item::Int(x), Item::Int(y)) = (&a.0, &b.0) {
        if *y == 0 {
            return Err(XError::new("FOAR0001", "integer division by zero"));
        }
        return Ok(Item::Int(x / y));
    }
    let x = a.0.to_number().ok_or_else(|| {
        XError::new("XPTY0004", "integer division operand is not numeric")
    })?;
    let y = b.0.to_number().ok_or_else(|| {
        XError::new("XPTY0004", "integer division operand is not numeric")
    })?;
    // Division by zero takes precedence over NaN/INF operand errors in
    // XPath's numeric-integer-divide rules; this matches upstream Xidel.
    if y == 0.0 {
        return Err(XError::new("FOAR0001", "integer division by zero"));
    }
    if x.is_nan() || y.is_nan() || x.is_infinite() {
        return Err(XError::new(
            "FOAR0002",
            "integer division requires finite operands",
        ));
    }
    if y.is_infinite() {
        return Ok(Item::Int(0));
    }
    let q = x / y;
    if !q.is_finite() {
        return Err(XError::new(
            "FOAR0002",
            "integer division result is not finite",
        ));
    }
    let truncated = q.trunc();
    if truncated < i64::MIN as f64 || truncated > i64::MAX as f64 {
        return Err(XError::new(
            "FOAR0002",
            "integer division result is out of range",
        ));
    }
    Ok(Item::Int(truncated as i64))
}

impl Item {
    fn as_f64(&self) -> f64 {
        self.to_number().unwrap_or(f64::NAN)
    }
}

fn negate_number(n: (Item, bool)) -> Item {
    if is_decimal(&n.0) {
        if let Some(decimal) = decimal_from_item(&n.0) {
            return decimal_item(-decimal);
        }
    }
    match n.0 {
        Item::Int(i) => Item::Int(-i),
        Item::Float(f) => Item::Float(-f),
        other => other,
    }
}

fn add_numbers(a: (Item, bool), b: (Item, bool)) -> Item {
    if is_decimal(&a.0) || is_decimal(&b.0) {
        if let (Some(left), Some(right)) = (decimal_from_item(&a.0), decimal_from_item(&b.0)) {
            return decimal_item(left + right);
        }
    }
    match (&a.0, &b.0) {
        (Item::Int(x), Item::Int(y)) => x
            .checked_add(*y)
            .map(Item::Int)
            .unwrap_or_else(|| Item::Float(*x as f64 + *y as f64)),
        (x, y) => Item::Float(x.as_f64() + y.as_f64()),
    }
}

fn mul_numbers(a: (Item, bool), b: (Item, bool)) -> Item {
    if is_decimal(&a.0) || is_decimal(&b.0) {
        if let (Some(left), Some(right)) = (decimal_from_item(&a.0), decimal_from_item(&b.0)) {
            return decimal_item(left * right);
        }
    }
    match (&a.0, &b.0) {
        (Item::Int(x), Item::Int(y)) => x
            .checked_mul(*y)
            .map(Item::Int)
            .unwrap_or_else(|| Item::Float(*x as f64 * *y as f64)),
        (x, y) => Item::Float(x.as_f64() * y.as_f64()),
    }
}

fn decimal_arithmetic(op: BinaryOp, left: BigDecimal, right: BigDecimal) -> XResult<Item> {
    let value = match op {
        BinaryOp::Add => left + right,
        BinaryOp::Sub => left - right,
        BinaryOp::Mul => left * right,
        BinaryOp::Div => {
            if right == 0 {
                return Err(XError::new("FOAR0001", "division by zero"));
            }
            (left / right).with_scale_round(18, RoundingMode::HalfEven)
        }
        BinaryOp::Idiv => {
            if right == 0 {
                return Err(XError::new("FOAR0001", "integer division by zero"));
            }
            let quotient = (left / right).with_scale_round(0, RoundingMode::Down);
            return quotient
                .to_i64()
                .map(Item::Int)
                .ok_or_else(|| XError::new("FOAR0002", "integer division result is out of range"));
        }
        BinaryOp::Mod => {
            if right == 0 {
                return Err(XError::new("FOAR0001", "integer modulo by zero"));
            }
            left % right
        }
        _ => return Err(XError::new("XPTY0004", "unsupported decimal operation")),
    };
    Ok(decimal_item(value))
}

fn copy_item_jsoniq(item: &Item) -> Item {
    match item {
        Item::Node(n) if n.is_element() => {
            let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
            let elem = doc.push_node(NodeKindTag::Element, &n.node().name, "");
            doc.nodes[elem].prefix = n.node().prefix.clone();
            doc.nodes[elem].namespace = n.node().namespace.clone();
            for a in n.attr_nodes() {
                if let Some(at) = a.attribute() {
                    let idx = doc.add_attribute(elem, &at.name, &at.value);
                    doc.attrs[idx].prefix = at.prefix.clone();
                    doc.attrs[idx].namespace = at.namespace.clone();
                }
            }
            for child in n.children() {
                crate::dom::clone_node_into(&child, &mut doc, elem);
            }
            doc.append_child(doc.root, elem);
            doc.synthetic = true;
            doc.finalize_order();
            let frozen = doc.freeze();
            Item::Node(NodeRef {
                doc: frozen,
                id: elem,
                attr: None,
            })
        }
        Item::Array(members) => Item::Array(
            members
                .iter()
                .map(|m| m.iter().map(copy_item_jsoniq).collect())
                .collect(),
        ),
        Item::Object(props) => Item::Object(
            props
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(copy_item_jsoniq).collect()))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn nodes_of(seq: &Sequence) -> Vec<NodeRef> {
    seq.iter()
        .filter_map(|i| match i {
            Item::Node(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

pub fn sort_dedup_nodes(seq: Sequence) -> Sequence {
    let mut nodes: Vec<NodeRef> = seq
        .into_iter()
        .filter_map(|i| match i {
            Item::Node(n) => Some(n),
            _ => None,
        })
        .collect();
    nodes.sort_by_key(|n| n.order_key());
    nodes.dedup();
    nodes.into_iter().map(Item::Node).collect()
}

fn axis_nodes(node: &NodeRef, axis: Axis) -> Vec<NodeRef> {
    use Axis::*;
    let mut out = Vec::new();
    match axis {
        Child => {
            if node.is_attribute() {
            } else {
                out.extend(node.children());
            }
        }
        Attribute => {
            out.extend(node.attr_nodes());
        }
        SelfAxis => out.push(node.clone()),
        Parent => {
            if let Some(p) = node.parent() {
                out.push(p);
            }
        }
        Ancestor => {
            let mut cur = node.parent();
            while let Some(p) = cur {
                out.push(p.clone());
                cur = p.parent();
            }
        }
        AncestorOrSelf => {
            out.push(node.clone());
            let mut cur = node.parent();
            while let Some(p) = cur {
                out.push(p.clone());
                cur = p.parent();
            }
        }
        Descendant => {
            if node.is_attribute() {
            } else {
                out.extend(node.descendants());
            }
        }
        DescendantOrSelf => {
            out.extend(node.descendants_or_self());
        }
        FollowingSibling | PrecedingSibling => {
            if let Some(p) = node.parent() {
                let sibs = p.children();
                if let Some(pos) = sibs.iter().position(|s| s == node) {
                    if axis == FollowingSibling {
                        out.extend(sibs[pos + 1..].iter().cloned());
                    } else {
                        out.extend(sibs[..pos].iter().rev().cloned());
                    }
                }
            }
        }
        Following | Preceding => {
            let root = node.root();
            let all = root.descendants_or_self();
            let key = node.order_key();
            let descendants: Vec<NodeRef> = if node.is_attribute() {
                Vec::new()
            } else {
                node.descendants()
            };
            for cand in all {
                if cand.is_attribute() {
                    continue;
                }
                let ck = cand.order_key();
                if axis == Following && ck > key && !descendants.contains(&cand) && cand != *node {
                    out.push(cand.clone());
                }
                if axis == Preceding && ck < key {
                    // Exclude ancestors.
                    let mut is_ancestor = false;
                    let mut cur = node.parent();
                    while let Some(p) = cur {
                        if p == cand {
                            is_ancestor = true;
                            break;
                        }
                        cur = p.parent();
                    }
                    if !is_ancestor {
                        out.push(cand.clone());
                    }
                }
            }
        }
    }
    out
}

fn name_matches(node: &NodeRef, wanted: &str) -> bool {
    // Parser-resolved names are encoded as Q{namespace-uri}local.  A
    // namespaced match compares both the namespace URI and the local name;
    // unresolvable/unprefixed names keep Xidel's local-name behavior.
    let (wanted_ns, wanted_local) = if let Some(rest) = wanted.strip_prefix("Q{") {
        if let Some(end) = rest.find('}') {
            (Some(&rest[..end]), &rest[end + 1..])
        } else {
            (None, wanted.rsplit(':').next().unwrap_or(wanted))
        }
    } else {
        (None, wanted.rsplit(':').next().unwrap_or(wanted))
    };
    let local = node.local_name();
    let ci = node.format() == crate::dom::InputFormat::Html;
    let local_ok = if ci {
        local.eq_ignore_ascii_case(wanted_local)
    } else {
        local == wanted_local
    };
    if !local_ok {
        return false;
    }
    match wanted_ns {
        Some(uri) => node.namespace().as_deref().unwrap_or("") == uri,
        None => true,
    }
}

fn node_test_matches(node: &NodeRef, test: &NodeTest, axis: Axis) -> bool {
    match test {
        NodeTest::AnyNode => true,
        NodeTest::Text => node.is_text(),
        NodeTest::Comment => node.is_comment(),
        NodeTest::ProcessingInstruction(target) => {
            node.is_pi() && target.as_ref().map(|t| t == &node.node().name).unwrap_or(true)
        }
        NodeTest::Element(name) => {
            node.is_element()
                && name
                    .as_ref()
                    .map(|n| name_matches(node, n))
                    .unwrap_or(true)
        }
        NodeTest::Attribute(name) => {
            node.is_attribute()
                && name
                    .as_ref()
                    .map(|n| name_matches(node, n))
                    .unwrap_or(true)
        }
        NodeTest::Document => node.is_document(),
        NodeTest::Name(nt) => {
            let principal_is_attr = axis == Axis::Attribute;
            if node.is_attribute() != principal_is_attr {
                if node.is_attribute() {
                    // A NameTest on self::@foo? still matches if explicitly an attr.
                } else if !node.is_element() {
                    return false;
                }
            }
            match nt {
                NameTest::Wildcard => {
                    if principal_is_attr {
                        node.is_attribute()
                    } else {
                        node.is_element()
                    }
                }
                NameTest::QName(q) => name_matches(node, q),
                NameTest::AnyPrefixLocal(local) => name_matches(node, local),
                NameTest::PrefixAny(prefix) => {
                    let p = if let Some(a) = node.attribute() {
                        a.prefix.as_deref().unwrap_or("")
                    } else {
                        node.node().prefix.as_deref().unwrap_or("")
                    };
                    p == prefix
                }
                NameTest::NamespaceWildcard(uri) => {
                    node.namespace().as_deref().unwrap_or("") == uri
                }
            }
        }
    }
}

fn json_descendants_or_self(item: &Item, out: &mut Vec<Item>) {
    out.push(item.clone());
    match item {
        Item::Object(props) => {
            for (_, v) in props {
                for it in v {
                    json_descendants_or_self(it, out);
                }
            }
        }
        Item::Array(members) => {
            for m in members {
                for it in m {
                    json_descendants_or_self(it, out);
                }
            }
        }
        _ => {}
    }
}

fn json_children(item: &Item) -> Vec<Item> {
    match item {
        Item::Object(props) => props.iter().flat_map(|(_, v)| v.clone()).collect(),
        Item::Array(members) => members.iter().flat_map(|m| m.clone()).collect(),
        _ => Vec::new(),
    }
}

fn lookup_single(base: &Item, key: &LookupKey, out: &mut Vec<Item>) {
    match (base, key) {
        (Item::Object(props), LookupKey::Name(n)) => {
            out.extend(object_get(props, n).into_iter().flatten().cloned());
        }
        (Item::Object(props), LookupKey::Integer(i)) => {
            out.extend(
                object_get(props, &i.to_string())
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        (Item::Array(members), LookupKey::Integer(i)) => {
            out.extend(
                array_index(*i, members.len())
                    .and_then(|index| members.get(index))
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        _ => {}
    }
}

fn lookup_borrowed(base_seq: &[Item], key: &LookupKey) -> Option<Sequence> {
    if matches!(key, LookupKey::Key(_)) {
        return None;
    }
    let mut out = Vec::new();
    for base in base_seq {
        match key {
            LookupKey::Wildcard => match base {
                Item::Object(props) => {
                    for (_, value) in props {
                        out.extend(value.clone());
                    }
                }
                Item::Array(members) => {
                    for member in members {
                        out.extend(member.clone());
                    }
                }
                _ => {}
            },
            _ => lookup_key_into(base, key, &mut out),
        }
    }
    Some(out)
}

fn lookup_owned(base: Item, key: &LookupKey, out: &mut Vec<Item>) {
    match (base, key) {
        (Item::Object(mut props), LookupKey::Name(name)) => {
            if let Some(position) = props.iter().position(|(key, _)| key == name) {
                let (_, value) = props.swap_remove(position);
                out.extend(value);
            }
        }
        (Item::Object(mut props), LookupKey::Integer(index)) => {
            let name = index.to_string();
            if let Some(position) = props.iter().position(|(key, _)| key == &name) {
                let (_, value) = props.swap_remove(position);
                out.extend(value);
            }
        }
        (Item::Array(mut members), LookupKey::Integer(index)) => {
            out.extend(take_array_member(&mut members, *index).into_iter().flatten());
        }
        _ => {}
    }
}

fn array_index(index: i64, length: usize) -> Option<usize> {
    let index = usize::try_from(index).ok()?.checked_sub(1)?;
    (index < length).then_some(index)
}

fn take_array_member(members: &mut Vec<Sequence>, index: i64) -> Option<Sequence> {
    let index = array_index(index, members.len())?;
    Some(members.swap_remove(index))
}

fn lookup_key_into(base: &Item, key: &LookupKey, out: &mut Vec<Item>) {
    if matches!(key, LookupKey::Wildcard) {
        match base {
            Item::Object(props) => {
                for (_, v) in props {
                    out.extend(v.clone());
                }
            }
            Item::Array(members) => {
                for m in members {
                    out.extend(m.clone());
                }
            }
            _ => {}
        }
    } else {
        lookup_single(base, key, out);
    }
}

fn json_step_candidates(items: &[Item], step: &Step) -> Vec<Item> {
    let mut out = Vec::new();
    for item in items {
        match step.axis {
            Axis::SelfAxis => match &step.test {
                NodeTest::AnyNode => out.push(item.clone()),
                NodeTest::Name(nt) => lookup_json_name(item, nt, &mut out),
                _ => {}
            },
            Axis::Child | Axis::Attribute => match &step.test {
                NodeTest::AnyNode => out.extend(json_children(item)),
                NodeTest::Name(nt) => lookup_json_name(item, nt, &mut out),
                _ => {}
            },
            Axis::DescendantOrSelf | Axis::Descendant => {
                let mut all = Vec::new();
                json_descendants_or_self(item, &mut all);
                let start = if step.axis == Axis::Descendant { 1 } else { 0 };
                match &step.test {
                    NodeTest::AnyNode => out.extend(all[start..].iter().cloned()),
                    NodeTest::Name(nt) => {
                        for it in &all[start..] {
                            lookup_json_name(it, nt, &mut out);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

fn lookup_json_name(item: &Item, nt: &NameTest, out: &mut Vec<Item>) {
    match nt {
        NameTest::Wildcard => out.extend(json_children(item)),
        NameTest::QName(q) => {
            let local = if let Some(rest) = q.strip_prefix("Q{") {
                rest.find('}').map(|end| &rest[end + 1..]).unwrap_or(q)
            } else {
                q.rsplit(':').next().unwrap_or(q)
            };
            lookup_single(item, &LookupKey::Name(local.to_string()), out);
        }
        NameTest::AnyPrefixLocal(local) => {
            lookup_single(item, &LookupKey::Name(local.clone()), out);
        }
        NameTest::PrefixAny(_) | NameTest::NamespaceWildcard(_) => {}
    }
}

fn object_get_from_array(members: &[Sequence], key: &str) -> Option<Sequence> {
    for m in members {
        for it in m {
            if let Item::Object(props) = it {
                if let Some(v) = object_get(props, key) {
                    return Some(v.clone());
                }
            }
        }
    }
    None
}

fn make_attribute_node(name: &str, value: &str) -> XResult<NodeRef> {
    let mut doc = crate::dom::Document::new(crate::dom::InputFormat::Xml, "", None);
    let owner = doc.push_node(NodeKindTag::Element, "_attr", "");
    let (attr_name, namespace_uri) = decode_expanded_name(name);
    if !crate::dom::is_valid_xml_name(&attr_name) {
        return Err(XError::new("XQDY0074", "invalid constructed attribute name"));
    }
    let idx = doc.add_attribute(owner, &attr_name, value);
    if let Some(uri) = namespace_uri {
        doc.attrs[idx].namespace = Some(uri);
    }
    doc.append_child(doc.root, owner);
    doc.finalize_order();
    let frozen = doc.freeze();
    Ok(NodeRef::from_attr(frozen, idx))
}

fn decode_expanded_name(name: &str) -> (String, Option<String>) {
    if let Some(rest) = name.strip_prefix("Q{") {
        if let Some(end) = rest.find('}') {
            let uri = &rest[..end];
            let qname = &rest[end + 1..];
            let namespace = if uri.is_empty() {
                None
            } else {
                Some(uri.to_string())
            };
            return (qname.to_string(), namespace);
        }
    }
    (name.to_string(), None)
}

fn set_property_path(
    root: &Sequence,
    path: &[LookupKey],
    value: Sequence,
    ctx: &EvalCtx,
    runtime: &mut Runtime,
) -> XResult<Sequence> {
    if path.is_empty() {
        return Ok(value);
    }
    if root.len() != 1 {
        return Err(XError::new(
            "XPTY0004",
            "property assignment requires a singleton root variable",
        ));
    }
    let keys: Vec<LookupKey> = path.to_vec();
    let updated = set_property_item(&root[0], &keys, value, ctx, runtime)?;
    Ok(vec![updated])
}

fn set_property_item(
    item: &Item,
    path: &[LookupKey],
    value: Sequence,
    ctx: &EvalCtx,
    runtime: &mut Runtime,
) -> XResult<Item> {
    if path.len() == 1 {
        let key = &path[0];
        match (item, key) {
            (Item::Object(props), LookupKey::Name(n)) => {
                let mut p = props.clone();
                object_set(&mut p, n, value);
                return Ok(Item::Object(p));
            }
            (Item::Object(props), LookupKey::Key(e)) => {
                let c = ctx.with_item(item.clone());
                let ks = runtime.eval_expr(e, &c)?;
                let name = ks.first().map(|i| i.string_value()).unwrap_or_default();
                let mut p = props.clone();
                object_set(&mut p, &name, value);
                return Ok(Item::Object(p));
            }
            (Item::Array(members), LookupKey::Integer(i)) => {
                let mut m = members.clone();
                if *i < 1 || (*i as usize) > m.len() {
                    return Err(XError::new("FOAY0001", "array index out of bounds in assignment"));
                }
                m[*i as usize - 1] = value;
                return Ok(Item::Array(m));
            }
            (Item::Array(members), LookupKey::Name(n)) => {
                // Map assignment over arrays of objects.
                let mut m = members.clone();
                for member in m.iter_mut() {
                    let mut new_seq = Vec::new();
                    for it in member.iter() {
                        new_seq.push(set_property_item(
                            it,
                            &[LookupKey::Name(n.clone())],
                            value.clone(),
                            ctx,
                            runtime,
                        )?);
                    }
                    *member = new_seq;
                }
                return Ok(Item::Array(m));
            }
            _ => {
                return Err(XError::new(
                    "XPTY0004",
                    "cannot assign a property of this value",
                ));
            }
        }
    }
    let head = &path[0];
    let tail = &path[1..];
    match (item, head) {
        (Item::Object(props), LookupKey::Name(n)) => {
            let child = object_get(props, n)
                .cloned()
                .ok_or_else(|| XError::new("XPDY0002", format!("property `{}` does not exist", n)))?;
            let new_child = set_property_path(&child, tail, value, ctx, runtime)?;
            let mut p = props.clone();
            object_set(&mut p, n, new_child);
            Ok(Item::Object(p))
        }
        (Item::Array(members), LookupKey::Integer(i)) => {
            if *i < 1 || (*i as usize) > members.len() {
                return Err(XError::new("FOAY0001", "array index out of bounds in assignment"));
            }
            let child = &members[*i as usize - 1];
            let new_child = set_property_path(child, tail, value, ctx, runtime)?;
            let mut m = members.clone();
            m[*i as usize - 1] = new_child;
            Ok(Item::Array(m))
        }
        _ => Err(XError::new("XPTY0004", "cannot traverse property for assignment")),
    }
}

fn cast_item(item: &Item, local_type: &str) -> XResult<Item> {
    let t = local_type.trim();
    match t {
        "string" | "untypedAtomic" | "normalizedString" | "token" => Ok(Item::String(item.string_value())),
        "integer" | "int" | "long" | "short" | "byte" | "nonNegativeInteger" | "positiveInteger" | "unsignedInt" => {
            item.to_i64()
                .map(Item::Int)
                .ok_or_else(|| XError::new("FORG0001", format!("cannot cast `{}` to xs:{}", item.string_value(), t)))
        }
        "decimal" | "double" | "float" => item
            .to_number()
            .map(Item::Float)
            .ok_or_else(|| XError::new("FORG0001", format!("cannot cast `{}` to xs:{}", item.string_value(), t))),
        "boolean" => match item {
            Item::Bool(_) => Ok(item.clone()),
            Item::Int(i) => Ok(Item::Bool(*i != 0)),
            Item::Float(f) => Ok(Item::Bool(*f != 0.0 && !f.is_nan())),
            Item::String(_) | Item::Node(_) => {
                let s = item.string_value();
                let t = s.trim();
                if t.eq_ignore_ascii_case("true") || t == "1" {
                    Ok(Item::Bool(true))
                } else if t.eq_ignore_ascii_case("false") || t == "0" {
                    Ok(Item::Bool(false))
                } else {
                    Err(XError::new("FORG0001", format!("cannot cast `{}` to xs:boolean", s)))
                }
            }
            _ => Err(XError::new("FORG0001", "cannot cast value to xs:boolean")),
        },
        _ => Ok(Item::String(item.string_value())),
    }
}

fn instance_of(seq: &Sequence, type_spec: &str) -> bool {
    let spec = type_spec.trim();
    let (base, card) = if let Some(b) = spec.strip_suffix('?') {
        (b, '?')
    } else if let Some(b) = spec.strip_suffix('*') {
        (b, '*')
    } else if let Some(b) = spec.strip_suffix('+') {
        (b, '+')
    } else {
        (spec, '1')
    };
    let base = base.trim();
    if base == "empty-sequence()" || base == "empty-sequence" {
        return seq.is_empty() && card == '1';
    }
    let card_ok = match card {
        '?' => seq.len() <= 1,
        '*' => true,
        '+' => !seq.is_empty(),
        _ => seq.len() == 1,
    };
    if !card_ok {
        return false;
    }
    if seq.is_empty() {
        return true;
    }
    seq.iter().all(|it| {
        let annotation = it.annotation().map(str::to_string);
        let it = it.untyped();
        if let Some(open) = base.find('(') {
            let kind = base[..open].trim();
            let inner = base[open + 1..]
                .strip_suffix(')')
                .unwrap_or(&base[open + 1..])
                .trim();
            return match kind {
                "item" => true,
                "node" => it.is_node(),
                "element" => match it {
                    Item::Node(n) if n.is_element() => {
                        inner.is_empty()
                            || inner == "*"
                            || inner
                                .rsplit(':')
                                .next()
                                .map(|local| n.local_name() == local)
                                .unwrap_or(true)
                    }
                    _ => false,
                },
                "attribute" => match it {
                    Item::Node(n) if n.is_attribute() => {
                        inner.is_empty()
                            || inner == "*"
                            || inner
                                .rsplit(':')
                                .next()
                                .map(|local| n.local_name() == local)
                                .unwrap_or(true)
                    }
                    _ => false,
                },
                "text" => matches!(it, Item::Node(n) if n.is_text()),
                "comment" => matches!(it, Item::Node(n) if n.is_comment()),
                "processing-instruction" => matches!(it, Item::Node(n) if n.is_pi()),
                "document-node" => matches!(it, Item::Node(n) if n.is_document()),
                "function" => matches!(it, Item::Function(_)),
                "empty-sequence" => false,
                _ => false,
            };
        }
        let local = base.rsplit(':').next().unwrap_or(base);
        match local {
            "item" => true,
            "anyAtomicType" => matches!(
                it,
                Item::String(_) | Item::Bool(_) | Item::Int(_) | Item::Float(_)
            ),
            "string" | "untypedAtomic" | "normalizedString" | "token" | "anyURI" | "QName" => {
                matches!(it, Item::String(_))
            }
            "integer" | "int" | "long" | "short" | "byte" | "unsignedInt"
            | "unsignedLong" | "unsignedShort" | "unsignedByte"
            | "nonNegativeInteger" | "positiveInteger" | "negativeInteger"
            | "nonPositiveInteger" => matches!(it, Item::Int(_)),
            "double" => matches!(it, Item::Float(_) | Item::Int(_))
                && annotation.as_deref() != Some("xs:float"),
            "float" => annotation.as_deref() == Some("xs:float") && matches!(it, Item::Float(_)),
            "decimal" => matches!(it, Item::Int(_))
                || matches!(annotation.as_deref(), Some("xs:decimal" | "xs:decimal-literal")),
            "numeric" => matches!(it, Item::Float(_) | Item::Int(_))
                || matches!(annotation.as_deref(), Some("xs:decimal" | "xs:decimal-literal")),
            "boolean" => matches!(it, Item::Bool(_)),
            "node" => it.is_node(),
            "element" => matches!(it, Item::Node(n) if n.is_element()),
            "attribute" => matches!(it, Item::Node(n) if n.is_attribute()),
            "document-node" => matches!(it, Item::Node(n) if n.is_document()),
            "object" | "map" => matches!(it, Item::Object(_)),
            "array" => matches!(it, Item::Array(_)),
            "function" => matches!(it, Item::Function(_)),
            "null" => matches!(it, Item::Null),
            _ if base.starts_with("xs:") => matches!(it, Item::String(_)),
            _ => false,
        }
    })
}

fn coerce_declared_sequence(seq: Sequence, type_name: &str) -> XResult<Sequence> {
    let t = type_name.trim();
    let base = t.trim_end_matches(['?', '*', '+']);
    let local = base.rsplit(':').next().unwrap_or(base);
    let mut out = Vec::new();
    for it in seq {
        let cast = match local {
            "integer" | "int" | "boolean" | "decimal" | "double" | "float" | "string" => cast_item(&it, local)?,
            _ => it,
        };
        out.push(cast);
    }
    Ok(out)
}
