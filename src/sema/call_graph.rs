// SPDX-License-Identifier: MIT-0

//! Which functions each function calls and which globals it uses, recorded while the bodies are
//! checked, and the rule built on them (0022): a top-level call may not reach a global before the
//! global is assigned.
//!
//! Function definitions do nothing at run time, so the only thing a top-level call can get wrong
//! about order is a global: one that a function it reaches uses, but that is assigned only further
//! down. Inside a body, `::name` must already be assigned above the function, which keeps each
//! function's own requirement above its definition; only the top-level calls need checking.

use super::*;

/// One use of a global: where the global is first assigned, which global, and the function that
/// uses it.
#[derive(Debug, Clone, Copy)]
struct GlobalUse {
    assigned_at: u32,
    global: SymId,
    function: SymId,
}

#[derive(Default)]
pub(super) struct CallGraph {
    /// Every function, in definition order, so the walks below are deterministic.
    functions: Vec<SymId>,
    /// The user functions each function calls, each listed once.
    callees: FxHashMap<SymId, Vec<SymId>>,
    /// The globals each function uses (reads, writes, element writes, f-string holes), each once.
    globals_used: FxHashMap<SymId, Vec<SymId>>,
    /// Where each global's first top-level assignment ends: the global holds a value from there on.
    assigned_at: FxHashMap<SymId, u32>,
    /// Every call in top-level code, in source order.
    top_level_calls: Vec<(SymId, Span)>,
}

impl CallGraph {
    pub(super) fn add_function(&mut self, function: SymId) {
        self.functions.push(function);
    }

    /// Records a call to the user function `callee`, from `caller` or, for `None`, top-level code.
    pub(super) fn record_call(&mut self, caller: Option<SymId>, callee: SymId, span: Span) {
        match caller {
            Some(caller) => push_once(self.callees.entry(caller).or_default(), callee),
            None => self.top_level_calls.push((callee, span)),
        }
    }

    pub(super) fn record_global_use(&mut self, function: SymId, global: SymId) {
        push_once(self.globals_used.entry(function).or_default(), global);
    }

    /// Records that `global` is assigned by a top-level statement ending at `statement_end`. Only
    /// the first assignment counts: from then on the global always holds a value.
    pub(super) fn record_assignment(&mut self, global: SymId, statement_end: u32) {
        self.assigned_at.entry(global).or_insert(statement_end);
    }

    pub(super) fn callees(&self, function: SymId) -> &[SymId] {
        self.callees.get(&function).map_or(&[], Vec::as_slice)
    }

    /// The first top-level call that reaches a global assigned only after it.
    pub(super) fn check_top_level_calls(&self, names: &[&str]) -> Result<(), SemaError> {
        let latest = self.latest_use_reached();
        for &(callee, span) in &self.top_level_calls {
            let Some(global_use) = latest.get(&callee) else {
                continue;
            };
            if global_use.assigned_at <= span.start {
                continue;
            }
            let name = |sym_id: SymId| names[sym_id.value()];
            let through = match global_use.function == callee {
                true => String::new(),
                false => format!(" (in `{}()`)", name(global_use.function)),
            };
            let message = format!(
                "`{}()` uses `::{}`{through}, which is assigned only after this call.",
                name(callee),
                name(global_use.global),
            );
            return Err(SemaError {
                kind: SemaErrorKind::Coded(DiagnosticCode::GlobalUsedBeforeAssignment, message),
                span,
            });
        }
        Ok(())
    }

    /// For each function, the use of the latest-assigned global among everything it can reach,
    /// itself included.
    ///
    /// A fixpoint: a caller takes a callee's answer when it is later, until nothing changes. Values
    /// only grow and there are finitely many, so it ends, and cycles need no special case. A tie
    /// keeps what a function already has, so its own use is named before a callee's.
    fn latest_use_reached(&self) -> FxHashMap<SymId, GlobalUse> {
        let mut latest: FxHashMap<SymId, GlobalUse> = FxHashMap::default();
        for &function in &self.functions {
            let own = self.globals_used.get(&function).into_iter().flatten();
            for &global in own {
                let global_use = GlobalUse {
                    assigned_at: self.assigned_at.get(&global).copied().unwrap_or(0),
                    global,
                    function,
                };
                raise(&mut latest, function, global_use);
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for &function in &self.functions {
                for &callee in self.callees(function) {
                    if let Some(&global_use) = latest.get(&callee) {
                        changed |= raise(&mut latest, function, global_use);
                    }
                }
            }
        }
        latest
    }
}

/// Makes `candidate` the latest use for `function` if it is assigned later than the current one.
fn raise(latest: &mut FxHashMap<SymId, GlobalUse>, function: SymId, candidate: GlobalUse) -> bool {
    match latest.get(&function) {
        Some(current) if current.assigned_at >= candidate.assigned_at => false,
        _ => {
            latest.insert(function, candidate);
            true
        }
    }
}

fn push_once(list: &mut Vec<SymId>, sym_id: SymId) {
    if !list.contains(&sym_id) {
        list.push(sym_id);
    }
}
