// SPDX-License-Identifier: MIT-0

//! Semantic analysis: the pass between [`crate::parser`] and code generation.
//!
//! The parser produces a structural [`ProgramAst`] with an unpopulated `types` arena. [`analyze`]
//! walks it, **resolves names** against a scope stack, **infers** every expression's [`PinpType`]
//! (writing it back into the arena), and **checks** the semantic rules — reporting the first
//! [`SemaError`]. Codegen then consumes the now-typed AST.
//!
//! Scoping mirrors the language: `scopes[0]` is global; a function pushes a frame seeded with its
//! parameters. A bare name resolves against the innermost frame only (never reaching globals from
//! inside a function); `::name` always targets the global frame.
//!
//! Two phases (0022): every function's signature is recorded first, so a call may name a function
//! defined anywhere, itself included, with no forward declaration. The bodies and the top-level
//! code are then checked in order. Last come the rules that need the whole program: the order of
//! top-level calls and globals ([`call_graph`]) and recursion that can never return
//! ([`recursion`]).

use rustc_hash::FxHashMap;

use crate::diagnostic::{Diagnose, Diagnostic, DiagnosticCode};
use crate::lexer::Span;
use crate::parser::{BuiltinMember, Node, PinpType, ProgramAst, SymId, TopLevel};

use call_graph::CallGraph;

mod analyzer;
mod call_graph;
mod recursion;

#[cfg(test)]
mod tests;

/// A semantic failure and the expression it is about. pinp is fail-fast: the first error stops the
/// pass.
///
/// The span is the node the walk was on when the rule failed — see `Analyzer::analyze_expr`, which
/// unwinds the position on success so an error raised *after* a node's operands were analysed is
/// still positioned on that node rather than on its last operand.
#[derive(Debug, Clone, PartialEq)]
pub struct SemaError {
    pub kind: SemaErrorKind,
    pub span: Span,
}

impl Diagnose for SemaError {
    fn to_diagnostic(&self) -> Diagnostic {
        match self.kind.code() {
            Some(code) => Diagnostic::new(code, self.span, self.kind.message()),
            None => Diagnostic::error(self.span, self.kind.message()),
        }
    }
}

/// Comparing an error to a bare kind ignores position, which is what a test asserting *which*
/// failure occurred wants to say.
impl PartialEq<SemaErrorKind> for SemaError {
    fn eq(&self, kind: &SemaErrorKind) -> bool {
        &self.kind == kind
    }
}

/// What kind of semantic failure occurred.
#[derive(Debug, Clone, PartialEq)]
pub enum SemaErrorKind {
    /// A name used but not bound: unknown variable, global, or function.
    UnknownSymbol(String),
    /// A type error: a mismatch, a bad promotion, or an operation on `Void`.
    Type(String),
    /// An error with a stable [`DiagnosticCode`] of its own.
    Coded(DiagnosticCode, String),
}

impl SemaErrorKind {
    /// The human-readable text, which every variant carries.
    pub fn message(&self) -> &str {
        match self {
            SemaErrorKind::UnknownSymbol(message)
            | SemaErrorKind::Type(message)
            | SemaErrorKind::Coded(_, message) => message,
        }
    }

    /// The error's stable code, if it has one.
    pub fn code(&self) -> Option<DiagnosticCode> {
        match self {
            SemaErrorKind::Coded(code, _) => Some(*code),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Type lattice helpers
// ---------------------------------------------------------------------------

/// `from` is assignable to `to` if identical, or by widening up the promotion lattice
/// `Bool -> Int -> Float`. Narrowing (e.g. `Float -> Int`, anything `-> Bool`) is never implicit.
/// `Never` is assignable to everything: no value of it ever arrives.
fn assignable(from: PinpType, to: PinpType) -> bool {
    use PinpType::*;
    from == to || from == Never || matches!((from, to), (Bool, Int) | (Bool, Float) | (Int, Float))
}

/// The wider of two types under the `Bool -> Int -> Float` lattice — the common type an `if`'s
/// branches join to. `Never` is the identity: a branch that returns does not take part. `None`
/// when neither is assignable to the other (e.g. a `Void` branch), which makes the whole `if`
/// `Void` and so usable only as a statement.
fn join(left: PinpType, right: PinpType) -> Option<PinpType> {
    if assignable(left, right) {
        Some(right)
    } else if assignable(right, left) {
        Some(left)
    } else {
        None
    }
}

/// One dimension's selector in a `Node::Index2D` expression after sema classification.
enum DimSelector {
    /// A scalar (`Int`/`Bool`) — bounds-checked at runtime.
    Index,
    /// A range or FullExtent — compile-time bounds-checked; carries the slice length.
    Slice(usize),
}

/// Whether `pinp_type` is a scalar arithmetic/comparison operand — `Bool`/`Int`/`Float`, not `Void`
/// and not an aggregate like `Range`.
fn numeric(pinp_type: PinpType) -> bool {
    matches!(pinp_type, PinpType::Bool | PinpType::Int | PinpType::Float)
}

/// Whether `pinp_type` promotes to `Int` (rather than forcing a `Float` result): `Bool` or `Int`.
fn int_like(pinp_type: PinpType) -> bool {
    matches!(pinp_type, PinpType::Bool | PinpType::Int)
}

// ---------------------------------------------------------------------------
// The analysis pass
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Signature {
    params: Vec<PinpType>,
    return_type: PinpType,
}

/// Infers types and checks the semantic rules, filling the AST's `types` and `builtin_members`
/// arenas in place.
pub fn analyze(ast: &mut ProgramAst) -> Result<(), SemaError> {
    // Borrow the read-only structure and the writable arenas as disjoint fields.
    let ProgramAst {
        nodes,
        types,
        builtin_members,
        top_level,
        names,
        spans,
        ..
    } = ast;
    let mut analyzer = Analyzer {
        nodes,
        names,
        types,
        builtin_members,
        scopes: vec![FxHashMap::default()], // global frame
        fn_base: 0,
        funcs: FxHashMap::default(),
        spans,
        current_span: Span::UNKNOWN,
        loop_vars: Vec::new(),
        current_function: None,
        loops: Vec::new(),
        iterated: Vec::new(),
        call_graph: CallGraph::default(),
    };
    analyzer.record_signatures(top_level)?;
    for item in top_level.iter() {
        let result = match item {
            TopLevel::Stmt(stmt) => analyzer.analyze_stmt(stmt).map(|_| ()),
            TopLevel::Func(func) => analyzer.analyze_func(func),
        };
        // The walk records where it was as it goes; a rule only says what went wrong.
        result.map_err(|kind| SemaError {
            kind,
            span: analyzer.current_span,
        })?;
    }
    analyzer.call_graph.check_top_level_calls(analyzer.names)?;
    recursion::check(
        top_level,
        analyzer.nodes,
        analyzer.names,
        analyzer.spans,
        &analyzer.funcs,
    )
}

struct Analyzer<'ast, 'src> {
    nodes: &'ast [Node],
    names: &'ast [&'src str],
    types: &'ast mut Vec<PinpType>,
    /// Parallel to `nodes`; sema writes the resolved [`BuiltinMember`] for every `Node::Member`
    /// expression so codegen can pattern-match the enum without repeating string comparisons.
    builtin_members: &'ast mut Vec<Option<BuiltinMember>>,
    scopes: Vec<FxHashMap<SymId, PinpType>>,
    // Index of the current function's base frame; bare-name resolution searches `scopes[fn_base..]`
    // and never reaches the global frame from inside a function. `0` at the top level, where the
    // global frame *is* the base.
    fn_base: usize,
    funcs: FxHashMap<SymId, Signature>,
    /// Parallel to `nodes`: where each expression came from, so a failure can be positioned.
    spans: &'ast [Span],
    /// The node the walk is currently on. `analyze_expr` restores the caller's value on success,
    /// so after a child is analysed this is back to the parent — which is what makes an error
    /// raised once the operands are known point at the whole expression rather than its last
    /// operand.
    current_span: Span,
    // The loop variables of the enclosing `for`s; each is read-only inside its body, so an
    // assignment to one is rejected rather than allowed to corrupt the iteration counter.
    loop_vars: Vec<SymId>,
    /// The function being analysed, by name and return type; `None` at the top level, where
    /// `return` is an error.
    current_function: Option<(SymId, PinpType)>,
    /// The loops around the statement being analysed, innermost last, by label. Functions are
    /// defined only at the top level, so a function's body starts with this empty: `break` never
    /// reaches a caller's loop.
    loops: Vec<Option<SymId>>,
    /// The arrays the enclosing `for`s walk, by name and the index of the scope frame holding
    /// them; a write to one is rejected (0021).
    iterated: Vec<(SymId, usize)>,
    /// Calls and global uses, for the rules that need the whole program (0022).
    call_graph: CallGraph,
}
