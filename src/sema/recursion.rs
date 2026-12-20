// SPDX-License-Identifier: MIT-0

//! Recursion that can never return (0022), found after every body has been checked.
//!
//! Two mistakes are certain enough to be errors:
//!
//! * **Unconditional recursion** (PINP3014): functions that call themselves, or each other, on
//!   every path to a way out. None of them can return.
//! * **Unchanged recursion** (PINP3015): a self-call that passes the function its own parameters
//!   while nothing else it could depend on changes. The inner call starts where the outer one
//!   did, and PINP has no input, so it repeats forever.
//!
//! Both analyses are conservative: they may miss a mistake, never reject a function that can
//! return. What they miss, the runtime stack guard stops.

use rustc_hash::FxHashSet;

use super::*;
use crate::parser::{BinOp, Block, ExprId, FuncDef, Label, Place, Stmt};

/// The functions called so far on a path. `None` stands for no path at all — code that cannot be
/// reached — which is the identity when paths meet.
type Called = Option<FxHashSet<SymId>>;

/// Where paths meet, only what was called on every one of them was surely called.
fn meet(left: Called, right: Called) -> Called {
    match (left, right) {
        (None, called) | (called, None) => called,
        (Some(left), Some(right)) => Some(left.intersection(&right).copied().collect()),
    }
}

pub(super) fn check(
    top_level: &[TopLevel],
    nodes: &[Node],
    names: &[&str],
    spans: &[Span],
    funcs: &FxHashMap<SymId, Signature>,
) -> Result<(), SemaError> {
    let functions: Vec<&FuncDef> = top_level
        .iter()
        .filter_map(|item| match item {
            TopLevel::Func(func) => Some(func),
            TopLevel::Stmt(_) => None,
        })
        .collect();
    let must_call: FxHashMap<SymId, FxHashSet<SymId>> = functions
        .iter()
        .filter_map(|func| {
            let walk = MustCall {
                nodes,
                funcs,
                exits: None,
                loops: Vec::new(),
            };
            walk.function(func).map(|called| (func.name, called))
        })
        .collect();
    check_cycles(&functions, &must_call, names)?;
    for func in &functions {
        check_unchanged(func, nodes, names, spans, funcs)?;
    }
    Ok(())
}

// --- unconditional recursion -------------------------------------------------------------------

/// The ways out of the loops around the walk's position: what a `break` or `continue` carried to
/// each, innermost last.
struct LoopExits {
    label: Option<SymId>,
    breaks: Called,
    continues: Called,
}

/// Computes what a function surely calls before any way out: the meet of what each `return`
/// carries and of its normal end.
///
/// A loop is walked once. A second pass through it could only add calls, and the meet keeps the
/// first pass's smaller set, so one pass is exact for this question.
struct MustCall<'ast> {
    nodes: &'ast [Node],
    funcs: &'ast FxHashMap<SymId, Signature>,
    exits: Called,
    loops: Vec<LoopExits>,
}

impl MustCall<'_> {
    /// What `func` calls on every path to a way out, or `None` if it has no way out at all.
    fn function(mut self, func: &FuncDef) -> Option<FxHashSet<SymId>> {
        let normal_end = self.block(&func.body, Some(FxHashSet::default()));
        meet(self.exits, normal_end)
    }

    fn block(&mut self, block: &Block, mut called: Called) -> Called {
        for stmt in &block.stmts {
            called = self.stmt(stmt, called);
        }
        match block.result {
            Some(result) => self.expr(result, called),
            None => called,
        }
    }

    fn exprs(&mut self, exprs: impl IntoIterator<Item = ExprId>, called: Called) -> Called {
        exprs
            .into_iter()
            .fold(called, |called, expr_id| self.expr(expr_id, called))
    }

    fn stmt(&mut self, stmt: &Stmt, called: Called) -> Called {
        called.as_ref()?;
        match stmt {
            Stmt::Assign { values, .. } => self.exprs(values.iter().copied(), called),
            Stmt::Expr(expr_id) => self.expr(*expr_id, called),
            Stmt::IndexedAssign { index, value, .. } => self.exprs([*index, *value], called),
            Stmt::IndexedAssign2D {
                row, col, value, ..
            } => self.exprs([*row, *col, *value], called),
            // The condition runs at least once; the body may not run at all.
            Stmt::While { cond, body, label } => {
                let after_cond = self.expr(*cond, called);
                let exits = self.loop_body(*label, body, after_cond.clone());
                meet(after_cond, exits.breaks)
            }
            // The body runs at least once, then the condition, also after a `continue`.
            Stmt::Loop {
                body, cond, label, ..
            } => {
                let exits = self.loop_body(*label, body, called);
                let before_cond = meet(exits.after_body, exits.continues);
                let after_cond = self.expr(*cond, before_cond);
                meet(after_cond, exits.breaks)
            }
            // The source runs; the body may not.
            Stmt::For {
                source,
                body,
                label,
                ..
            }
            | Stmt::ForArray {
                source,
                body,
                label,
                ..
            } => {
                let after_source = self.expr(*source, called);
                let exits = self.loop_body(*label, body, after_source.clone());
                meet(after_source, exits.breaks)
            }
            Stmt::Return { value, .. } => {
                let called = match value {
                    Some(value) => self.expr(*value, called),
                    None => called,
                };
                self.exits = meet(self.exits.take(), called);
                None
            }
            Stmt::Break { label, .. } => {
                let loop_exits = self.target(*label);
                loop_exits.breaks = meet(loop_exits.breaks.take(), called);
                None
            }
            Stmt::Continue { label, .. } => {
                let loop_exits = self.target(*label);
                loop_exits.continues = meet(loop_exits.continues.take(), called);
                None
            }
        }
    }

    /// Walks a loop's body with its own exits, returning them along with the body's normal end.
    fn loop_body(&mut self, label: Option<Label>, body: &Block, called: Called) -> BodyExits {
        self.loops.push(LoopExits {
            label: label.map(|label| label.name),
            breaks: None,
            continues: None,
        });
        let after_body = self.block(body, called);
        let exits = self.loops.pop().expect("pushed above");
        BodyExits {
            after_body,
            breaks: exits.breaks,
            continues: exits.continues,
        }
    }

    /// The loop a `break` or `continue` leaves: the labelled one, or the innermost. Sema has
    /// already checked that it exists.
    fn target(&mut self, label: Option<Label>) -> &mut LoopExits {
        let position = match label {
            Some(label) => self
                .loops
                .iter()
                .rposition(|loop_exits| loop_exits.label == Some(label.name)),
            None => self.loops.len().checked_sub(1),
        };
        &mut self.loops[position.expect("sema checked the loop exists")]
    }

    fn expr(&mut self, expr_id: ExprId, called: Called) -> Called {
        called.as_ref()?;
        match self.nodes[expr_id.value()].clone() {
            Node::Int(_)
            | Node::Float(_)
            | Node::Bool(_)
            | Node::Str(_)
            | Node::FStr { .. }
            | Node::Var(_)
            | Node::Global(_)
            | Node::FullExtent => called,
            Node::Unary { operand, .. } => self.expr(operand, called),
            Node::Member { object, .. } => self.expr(object, called),
            // The right operand of `and` and `or` may not run. Its `return`s still count as exits.
            Node::Bin {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
            } => {
                let after_lhs = self.expr(lhs, called);
                self.expr(rhs, after_lhs.clone());
                after_lhs
            }
            Node::Bin { lhs, rhs, .. } => self.exprs([lhs, rhs], called),
            Node::Call { callee, args } => {
                let called = self.exprs(args, called);
                called.map(|mut called| {
                    if self.funcs.contains_key(&callee) {
                        called.insert(callee);
                    }
                    called
                })
            }
            // Each condition runs once the ones before it were false; the arms meet.
            Node::If { arms, else_block } => {
                let mut before_cond = called;
                let mut result = None;
                for arm in &arms {
                    before_cond = self.expr(arm.cond, before_cond);
                    let arm_end = self.block(&arm.body, before_cond.clone());
                    result = meet(result, arm_end);
                }
                let otherwise = match &else_block {
                    Some(block) => self.block(block, before_cond),
                    None => before_cond,
                };
                meet(result, otherwise)
            }
            Node::Range {
                start, stop, step, ..
            } => self.exprs([start, stop].into_iter().chain(step), called),
            Node::Membership { value, range } => self.exprs([value, range], called),
            Node::ArrayLiteral { elements } => self.exprs(elements, called),
            Node::MatrixLiteral { rows } => self.exprs(rows.into_iter().flatten(), called),
            Node::Index { array, index } => self.exprs([array, index], called),
            Node::Index2D { matrix, row, col } => self.exprs([matrix, row, col], called),
            // The source runs; the element may not, if the source is empty.
            Node::Comprehension {
                element, source, ..
            } => {
                let after_source = self.expr(source, called);
                self.expr(element, after_source.clone());
                after_source
            }
        }
    }
}

struct BodyExits {
    after_body: Called,
    breaks: Called,
    continues: Called,
}

/// Reports the first function, in definition order, that lies on a cycle of must-calls. Being
/// first, it is the earliest-defined member of its cycle, which is named from it in call order.
fn check_cycles(
    functions: &[&FuncDef],
    must_call: &FxHashMap<SymId, FxHashSet<SymId>>,
    names: &[&str],
) -> Result<(), SemaError> {
    let order: FxHashMap<SymId, usize> = functions
        .iter()
        .enumerate()
        .map(|(index, func)| (func.name, index))
        .collect();
    // Successors in definition order, so the cycle found, and the message, do not depend on
    // hashing.
    let successors = |function: SymId| -> Vec<SymId> {
        let mut callees: Vec<SymId> = must_call
            .get(&function)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        callees.sort_by_key(|callee| order[callee]);
        callees
    };
    for func in functions {
        let Some(cycle) = shortest_cycle(func.name, successors) else {
            continue;
        };
        let quoted: Vec<String> = cycle
            .iter()
            .map(|member| format!("`{}()`", names[member.value()]))
            .collect();
        let message = match quoted.as_slice() {
            [only] => format!("{only} calls itself on every path, so it can never return."),
            [first, second] => format!(
                "{first} and {second} call each other on every path, so neither can return."
            ),
            [init @ .., last] => format!(
                "{} and {last} call each other on every path, so none can return.",
                init.join(", ")
            ),
            [] => unreachable!("a cycle has a member"),
        };
        return Err(SemaError {
            kind: SemaErrorKind::Coded(DiagnosticCode::UnconditionalRecursion, message),
            span: func.name_span,
        });
    }
    Ok(())
}

/// The shortest path of calls from `start` back to itself, `start` first, by breadth-first search.
fn shortest_cycle(start: SymId, successors: impl Fn(SymId) -> Vec<SymId>) -> Option<Vec<SymId>> {
    let mut came_from: FxHashMap<SymId, SymId> = FxHashMap::default();
    let mut frontier = std::collections::VecDeque::from([start]);
    while let Some(function) = frontier.pop_front() {
        for callee in successors(function) {
            if callee == start {
                let mut cycle = vec![function];
                while let Some(&previous) = came_from.get(cycle.last().expect("never empty")) {
                    cycle.push(previous);
                }
                cycle.reverse();
                return Some(cycle);
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = came_from.entry(callee) {
                entry.insert(function);
                frontier.push_back(callee);
            }
        }
    }
    None
}

// --- unchanged recursion -----------------------------------------------------------------------

/// What a function's body does that could make a self-call differ from its caller, and the
/// self-calls that pass its parameters straight through.
struct BodyFacts<'ast> {
    nodes: &'ast [Node],
    funcs: &'ast FxHashMap<SymId, Signature>,
    function: SymId,
    params: Vec<SymId>,
    /// A parameter assigned, a global written, a variable bound with a parameter's name, or a
    /// call to another user function: any of them, and the state may differ.
    state_may_change: bool,
    /// Self-calls whose arguments are the parameters, in order, in walk order.
    pass_through: Vec<ExprId>,
}

fn check_unchanged(
    func: &FuncDef,
    nodes: &[Node],
    names: &[&str],
    spans: &[Span],
    funcs: &FxHashMap<SymId, Signature>,
) -> Result<(), SemaError> {
    let mut facts = BodyFacts {
        nodes,
        funcs,
        function: func.name,
        params: func.params.iter().map(|param| param.name).collect(),
        state_may_change: false,
        pass_through: Vec::new(),
    };
    facts.block(&func.body);
    match facts.pass_through.first() {
        Some(&call) if !facts.state_may_change => {
            let message = format!(
                "`{}()` calls itself with its own parameters unchanged, so this call can never return.",
                names[func.name.value()]
            );
            Err(SemaError {
                kind: SemaErrorKind::Coded(DiagnosticCode::UnchangedRecursion, message),
                span: spans[call.value()],
            })
        }
        _ => Ok(()),
    }
}

impl BodyFacts<'_> {
    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(result) = block.result {
            self.expr(result);
        }
    }

    /// A write to `place`: a parameter or any global changes what a self-call would start from.
    fn write(&mut self, place: Place) {
        match place {
            Place::Global(_) => self.state_may_change = true,
            Place::Local(sym_id) => self.bind(sym_id),
        }
    }

    /// A name bound or assigned. If it is a parameter's, the parameter is either changed or
    /// hidden by another binding.
    fn bind(&mut self, sym_id: SymId) {
        if self.params.contains(&sym_id) {
            self.state_may_change = true;
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Assign {
                target_lists,
                values,
                ..
            } => {
                for place in target_lists.iter().flatten() {
                    self.write(*place);
                }
                values.iter().for_each(|value| self.expr(*value));
            }
            Stmt::Expr(expr_id) => self.expr(*expr_id),
            Stmt::IndexedAssign {
                target,
                index,
                value,
                ..
            } => {
                self.write(*target);
                self.expr(*index);
                self.expr(*value);
            }
            Stmt::IndexedAssign2D {
                target,
                row,
                col,
                value,
                ..
            } => {
                self.write(*target);
                [*row, *col, *value]
                    .into_iter()
                    .for_each(|expr_id| self.expr(expr_id));
            }
            Stmt::While { cond, body, .. } | Stmt::Loop { cond, body, .. } => {
                self.expr(*cond);
                self.block(body);
            }
            Stmt::For {
                var, source, body, ..
            } => {
                self.bind(*var);
                self.expr(*source);
                self.block(body);
            }
            Stmt::ForArray {
                binders,
                source,
                body,
                ..
            } => {
                binders.iter().for_each(|binder| self.bind(*binder));
                self.expr(*source);
                self.block(body);
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.expr(*value);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }

    fn expr(&mut self, expr_id: ExprId) {
        match self.nodes[expr_id.value()].clone() {
            Node::Int(_)
            | Node::Float(_)
            | Node::Bool(_)
            | Node::Str(_)
            | Node::FStr { .. }
            | Node::Var(_)
            | Node::Global(_)
            | Node::FullExtent => {}
            Node::Unary { operand, .. } => self.expr(operand),
            Node::Member { object, .. } => self.expr(object),
            Node::Bin { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            Node::Call { callee, args } => {
                if callee == self.function {
                    if self.passes_parameters_through(&args) {
                        self.pass_through.push(expr_id);
                    }
                } else if self.funcs.contains_key(&callee) {
                    self.state_may_change = true;
                }
                args.into_iter().for_each(|arg| self.expr(arg));
            }
            Node::If { arms, else_block } => {
                for arm in &arms {
                    self.expr(arm.cond);
                    self.block(&arm.body);
                }
                if let Some(block) = &else_block {
                    self.block(block);
                }
            }
            Node::Range {
                start, stop, step, ..
            } => [start, stop]
                .into_iter()
                .chain(step)
                .for_each(|part| self.expr(part)),
            Node::Membership { value, range } => {
                self.expr(value);
                self.expr(range);
            }
            Node::ArrayLiteral { elements } => {
                elements.into_iter().for_each(|element| self.expr(element))
            }
            Node::MatrixLiteral { rows } => rows
                .into_iter()
                .flatten()
                .for_each(|element| self.expr(element)),
            Node::Index { array, index } => {
                self.expr(array);
                self.expr(index);
            }
            Node::Index2D { matrix, row, col } => {
                [matrix, row, col]
                    .into_iter()
                    .for_each(|part| self.expr(part));
            }
            Node::Comprehension {
                element,
                var,
                source,
                ..
            } => {
                self.bind(var);
                self.expr(source);
                self.expr(element);
            }
        }
    }

    /// Whether the arguments are exactly the parameters, as bare names, in their order.
    fn passes_parameters_through(&self, args: &[ExprId]) -> bool {
        args.len() == self.params.len()
            && args
                .iter()
                .zip(&self.params)
                .all(|(arg, param)| self.nodes[arg.value()] == Node::Var(*param))
    }
}
