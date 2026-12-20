// SPDX-License-Identifier: MIT-0

//! Ownership of *managed* values — strings, arrays, and matrices: where they are copied and
//! freed, spelled out as IR operations.
//!
//! A managed value owns heap storage, so every one must be freed exactly once. Copying a string
//! copies its content; "copying" an array *retains* it (raises its reference count), and freeing
//! it *releases* it — the array is copied only when a shared one is written (`array_unique`). The
//! model:
//!
//! * **Owned and borrowed.** A fresh value — a literal, a conversion, a concatenation, a slice, a
//!   copy, a call's result — is *owned*: whoever receives it must free it or hand it on. A read of
//!   a variable is *borrowed*: the variable still owns it.
//! * **Slots.** Every managed variable and compiler temporary owns its value. Storing into one
//!   frees the value it held, and storing a borrowed value copies it. A function frees its slots
//!   before it returns; the top level frees the globals too. A slot never written holds the empty
//!   string or a null array, whose free is harmless.
//! * **Consumers.** An operation that only reads its managed operands — a join, a comparison, a
//!   length, an element read, a slice — takes an owned operand through an *ownership temporary* of
//!   its own, freed once the operation has run. A value discarded unread is freed at once.
//! * **Results.** A function's managed result is moved out to the caller, a borrowed one copied
//!   first, since the slot it was read from is freed on the way out.
//!
//! Ownership temporaries are what this module makes to move an owned value from where it is made
//! to where it is used: a read of one hands the value on, and none is freed at the end.

use super::*;
use crate::ir::RuntimeFunction;

/// Whether values of `pinp_type` own heap storage this module accounts for.
pub(super) fn is_managed(pinp_type: PinpType) -> bool {
    matches!(
        pinp_type,
        PinpType::Str | PinpType::Array(..) | PinpType::Matrix(..)
    )
}

impl Desugarer<'_> {
    /// Whether `node`, a managed value, hands over storage its receiver must free.
    pub(super) fn is_owned(&self, node: NodeId) -> bool {
        match self.function.arena.operations[node] {
            Operation::Constant(_)
            | Operation::Convert { .. }
            | Operation::Call { .. }
            | Operation::ArrayNew { .. }
            | Operation::ArrayAllocate { .. }
            | Operation::Slice { .. } => true,
            Operation::RuntimeCall { function, .. } => matches!(
                function,
                RuntimeFunction::StrConcat
                    | RuntimeFunction::StrCopy
                    | RuntimeFunction::ArrayRetain
            ),
            Operation::ReadLocal(local_id) => {
                self.function.ownership_temporaries.contains(&local_id)
            }
            _ => false,
        }
    }

    /// `value`, owned: a borrowed string is copied, a borrowed array retained.
    pub(super) fn owned(&mut self, value: NodeId) -> NodeId {
        if self.is_owned(value) {
            return value;
        }
        let (span, value_type) = (self.function.arena.spans[value], self.node_type(value));
        let args = self.function.arena.list(&[value]);
        let function = match value_type {
            PinpType::Str => RuntimeFunction::StrCopy,
            _ => RuntimeFunction::ArrayRetain,
        };
        self.push(Operation::RuntimeCall { function, args }, value_type, span)
    }

    /// The statement freeing `value`: a string freed, an array released.
    fn free(&mut self, value: NodeId, span: Span) -> NodeId {
        let function = match self.node_type(value) {
            PinpType::Str => RuntimeFunction::StrFree,
            _ => RuntimeFunction::ArrayRelease,
        };
        let args = self.function.arena.list(&[value]);
        let operation = Operation::RuntimeCall { function, args };
        let call = self.push(operation, PinpType::Void, span);
        self.statement_node(Operation::Evaluate(call), span)
    }

    /// Saves the owned `value` in a new ownership temporary, written in `out`; returns a read of
    /// it.
    fn save_owned(&mut self, value: NodeId, span: Span, out: &mut Vec<NodeId>) -> NodeId {
        let temporary = self.temporary(self.node_type(value));
        self.function.ownership_temporaries.insert(temporary);
        out.push(self.write_local(temporary, value, span));
        self.read_local(temporary, span)
    }

    /// Stores the managed `value` in `binding`: the old value freed, a borrowed one copied. The
    /// new value is computed first when it reads the binding or calls a function, which might free
    /// or replace what the binding holds.
    pub(super) fn store_managed(
        &mut self,
        binding: Binding,
        value: NodeId,
        span: Span,
        out: &mut Vec<NodeId>,
    ) {
        let mut value = self.owned(value);
        if self.reads_binding(value, binding) || self.calls_a_function(value) {
            value = self.save_owned(value, span, out);
        }
        let old = self.read(binding, span);
        out.push(self.free(old, span));
        let operation = match binding {
            Binding::Local(local_id) => Operation::WriteLocal { local_id, value },
            Binding::Global(global_id) => Operation::WriteGlobal { global_id, value },
        };
        out.push(self.statement_node(operation, span));
    }

    /// Discards `value`: an owned managed value is freed, anything else evaluated for its effect.
    pub(super) fn discard(&mut self, value: NodeId, span: Span, out: &mut Vec<NodeId>) {
        let statement = match is_managed(self.node_type(value)) && self.is_owned(value) {
            true => self.free(value, span),
            false => self.statement_node(Operation::Evaluate(value), span),
        };
        out.push(statement);
    }

    /// Builds `make(operands)` for an operation that only reads its managed operands. Owned ones
    /// are saved in ownership temporaries first and freed once it has run — and so is every
    /// borrowed one before an operand that calls a function, which could otherwise free it first.
    /// The result is then computed ahead of the statement too, into a temporary of its own.
    pub(super) fn consume(
        &mut self,
        mut operands: Vec<NodeId>,
        result_type: PinpType,
        span: Span,
        out: &mut Vec<NodeId>,
        make: impl FnOnce(&mut Self, &[NodeId]) -> Operation,
    ) -> NodeId {
        let owned: Vec<bool> = operands
            .iter()
            .map(|&operand| is_managed(self.node_type(operand)) && self.is_owned(operand))
            .collect();
        // An index that calls a function counts too: the call may free a borrowed array before it.
        let last = (0..operands.len())
            .rev()
            .find(|&index| owned[index] || self.calls_a_function(operands[index]));
        let Some(last) = last else {
            let operation = make(self, &operands);
            return self.push(operation, result_type, span);
        };
        let mut to_free = Vec::new();
        for index in 0..=last {
            let operand = operands[index];
            if !is_managed(self.node_type(operand)) {
                continue;
            }
            let call_follows = operands[index + 1..=last]
                .iter()
                .any(|&later| self.calls_a_function(later));
            if owned[index] || call_follows {
                let operand_span = self.function.arena.spans[operand];
                let value = self.owned(operand);
                if !self.is_ownership_temporary_read(value) {
                    operands[index] = self.save_owned(value, operand_span, out);
                }
                to_free.push((operands[index], operand_span));
            }
        }
        let operation = make(self, &operands);
        let consumed = self.push(operation, result_type, span);
        let result = match is_managed(result_type) {
            true => self.save_owned(consumed, span, out),
            false => {
                let temporary = self.temporary(result_type);
                out.push(self.write_local(temporary, consumed, span));
                self.read_local(temporary, span)
            }
        };
        for (temporary_read, temporary_span) in to_free {
            let again = self.reread_local(temporary_read);
            out.push(self.free(again, temporary_span));
        }
        result
    }

    /// Frees every managed value the function owns — its slots, and at the top level its globals
    /// — after computing `result`, which the frees must not reach. Returns the result to return:
    /// a managed value moved out, borrowed ones copied first.
    pub(super) fn free_on_exit(
        &mut self,
        result: Option<NodeId>,
        end_span: Span,
        out: &mut Vec<NodeId>,
    ) -> Option<NodeId> {
        let mut slots: Vec<Binding> = Vec::new();
        for (local_id, local) in self.function.arena.locals.iter() {
            let managed = is_managed(self.tables.types.get(local.type_id));
            if managed && !self.function.ownership_temporaries.contains(&local_id) {
                slots.push(Binding::Local(local_id));
            }
        }
        if self.function.is_entry {
            for (global_id, global) in self.tables.globals.iter() {
                if is_managed(self.tables.types.get(global.type_id)) {
                    slots.push(Binding::Global(global_id));
                }
            }
        }
        let result = result.map(|result| {
            let span = self.function.arena.spans[result];
            match self.node_type(result) {
                result_type if is_managed(result_type) => {
                    let value = self.owned(result);
                    match slots.is_empty() || self.is_ownership_temporary_read(value) {
                        true => value,
                        false => self.save_owned(value, span, out),
                    }
                }
                _ if slots.is_empty() || self.is_untouched_by_frees(result) => result,
                result_type => {
                    let temporary = self.temporary(result_type);
                    out.push(self.write_local(temporary, result, span));
                    self.read_local(temporary, span)
                }
            }
        });
        for slot in slots {
            let old = self.read(slot, end_span);
            out.push(self.free(old, end_span));
        }
        result
    }

    fn is_ownership_temporary_read(&self, node: NodeId) -> bool {
        matches!(self.function.arena.operations[node],
            Operation::ReadLocal(local_id) if self.function.ownership_temporaries.contains(&local_id))
    }

    /// Whether a result can be computed after the frees: a constant, or a read of a variable that
    /// is not a string.
    fn is_untouched_by_frees(&self, node: NodeId) -> bool {
        matches!(
            self.function.arena.operations[node],
            Operation::Constant(_) | Operation::ReadLocal(_) | Operation::ReadGlobal(_)
        )
    }

    /// Another node reading the local `read` reads.
    fn reread_local(&mut self, read: NodeId) -> NodeId {
        let Operation::ReadLocal(local_id) = self.function.arena.operations[read] else {
            unreachable!("an ownership temporary is read through `ReadLocal`")
        };
        let span = self.function.arena.spans[read];
        self.read_local(local_id, span)
    }

    fn reads_binding(&self, root: NodeId, binding: Binding) -> bool {
        let arena = &self.function.arena;
        let mut found = false;
        arena.for_each_in_tree(root, |node| {
            found |= match (arena.operations[node], binding) {
                (Operation::ReadLocal(read), Binding::Local(local_id)) => read == local_id,
                (Operation::ReadGlobal(read), Binding::Global(global_id)) => read == global_id,
                _ => false,
            };
        });
        found
    }

    pub(super) fn calls_a_function(&self, root: NodeId) -> bool {
        let arena = &self.function.arena;
        let mut found = false;
        arena.for_each_in_tree(root, |node| {
            found |= matches!(arena.operations[node], Operation::Call { .. });
        });
        found
    }
}
