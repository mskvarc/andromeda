//! The methods of a held trait one function body calls on the holder.
//!
//! A call reaches the holder through `self.field` for a field and through the
//! parameter's name for a parameter, or through a local bound to either: a
//! `let` whose value is the holder, and for a field a `let Self { field, .. }`
//! that takes it apart. A reference, a dereference, `clone`, `as_ref`,
//! `borrow`, `deref` and `Arc::clone` hand back the holder they are given.
//! Nested items are holders of their own and are not read.

use std::collections::BTreeSet;
use syn::{
    Block,
    Expr,
    ExprMethodCall,
    Ident,
    Item,
    Local,
    Member,
    Pat,
    UnOp,
    visit::{Visit, visit_expr_method_call, visit_local},
};

/// The methods that hand back the value they are called on, or a handle to it.
const PASSED_THROUGH: [&str; 4] = ["as_ref", "borrow", "clone", "deref"];

/// How a function body reaches the holder.
#[derive(Clone, Copy)]
pub(crate) enum Access<'a> {
    /// Through this field of `self`.
    Field(&'a Member),
    /// Through this parameter.
    Parameter(&'a Ident),
}

/// The methods among `methods` that `body` calls through `access`.
pub(crate) fn called_methods(body: &Block, access: Access<'_>, methods: &BTreeSet<String>) -> BTreeSet<String> {
    let mut calls = HeldCalls {
        access,
        methods,
        aliases: BTreeSet::new(),
        called: BTreeSet::new(),
    };
    calls.visit_block(body);
    calls.called
}

/// Collects the calls one body makes on one holder.
struct HeldCalls<'h> {
    /// How the body reaches the holder.
    access: Access<'h>,
    /// The methods of the held trait.
    methods: &'h BTreeSet<String>,
    /// The locals bound to the holder so far.
    aliases: BTreeSet<String>,
    /// The methods of the held trait called on the holder.
    called: BTreeSet<String>,
}

impl HeldCalls<'_> {
    /// Whether `expression` is the holder.
    fn is_holder(&self, expression: &Expr) -> bool {
        let expression = peeled(expression);
        if let Expr::Field(field) = expression {
            return matches!(self.access, Access::Field(member) if field.member == *member) && is_self(peeled(&field.base));
        }
        matches!(expression, Expr::Path(path) if path.qself.is_none() && path.path.get_ident().is_some_and(|name| self.names_holder(name)))
    }

    /// Whether a bare name is the holder: its parameter, or a local bound to it.
    fn names_holder(&self, name: &Ident) -> bool {
        matches!(self.access, Access::Parameter(parameter) if name == parameter) || self.aliases.contains(&name.to_string())
    }

    /// Record the name `pattern` binds the whole value to, if it binds one.
    fn bind(&mut self, pattern: &Pat) {
        if let Pat::Type(typed) = pattern {
            self.bind(&typed.pat);
        } else if let Pat::Ident(binding) = pattern
            && binding.subpat.is_none()
        {
            self.aliases.insert(binding.ident.to_string());
        }
    }

    /// Record the name `pattern`, taking `self` apart, binds the held field to.
    fn bind_member(&mut self, pattern: &Pat) {
        let Access::Field(member) = self.access else {
            return;
        };
        if let Pat::Type(typed) = pattern {
            self.bind_member(&typed.pat);
        } else if let Pat::Reference(reference) = pattern {
            self.bind_member(&reference.pat);
        } else if let Pat::Struct(destructured) = pattern {
            for field in destructured.fields.iter().filter(|field| field.member == *member) {
                self.bind(&field.pat);
            }
        }
    }
}

impl<'ast> Visit<'ast> for HeldCalls<'_> {
    fn visit_item(&mut self, _item: &'ast Item) {}

    fn visit_local(&mut self, local: &'ast Local) {
        visit_local(self, local);
        let Some(init) = &local.init else {
            return;
        };
        if self.is_holder(&init.expr) {
            self.bind(&local.pat);
        } else if is_self(peeled(&init.expr)) {
            self.bind_member(&local.pat);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        if self.methods.contains(&method) && self.is_holder(&call.receiver) {
            self.called.insert(method);
        }
        visit_expr_method_call(self, call);
    }
}

/// The expression `expression` hands back unchanged, through references,
/// dereferences, parentheses and the methods that pass their receiver through.
fn peeled(expression: &Expr) -> &Expr {
    if let Expr::Reference(reference) = expression {
        peeled(&reference.expr)
    } else if let Expr::Unary(unary) = expression
        && matches!(unary.op, UnOp::Deref(_))
    {
        peeled(&unary.expr)
    } else if let Expr::Paren(parenthesized) = expression {
        peeled(&parenthesized.expr)
    } else if let Expr::Group(grouped) = expression {
        peeled(&grouped.expr)
    } else if let Expr::MethodCall(call) = expression
        && call.args.is_empty()
        && PASSED_THROUGH.iter().any(|method| call.method == method)
    {
        peeled(&call.receiver)
    } else if let Expr::Call(call) = expression
        && call.args.len() == 1
        && calls_clone(&call.func)
        && let Some(cloned) = call.args.first()
    {
        peeled(cloned)
    } else {
        expression
    }
}

/// Whether a called function is a type's `clone`, as in `Arc::clone`.
fn calls_clone(function: &Expr) -> bool {
    let Expr::Path(path) = function else {
        return false;
    };
    path.path.segments.len() > 1 && path.path.segments.last().is_some_and(|segment| segment.ident == "clone")
}

/// Whether `expression` is `self`.
fn is_self(expression: &Expr) -> bool {
    matches!(expression, Expr::Path(path) if path.qself.is_none() && path.path.is_ident("self"))
}
