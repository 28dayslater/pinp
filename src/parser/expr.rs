// SPDX-License-Identifier: MIT-0

use super::*;
use crate::lexer::{Span, TokenKind, lex};

// ---------------------------------------------------------------------------
// Operator tables and binding powers
// ---------------------------------------------------------------------------

// Binding-power "table". See articles on Pratt parsing.
// Regarding performance, `match` is register-only and const-foldable; a static table would just add
// a load and an ordering footgun — no speedup.
fn infix(kind: TokenKind) -> Option<(u8, u8, BinOp)> {
    use BinOp::*;
    use TokenKind::*;
    Some(match kind {
        KwOr => (20, 21, Or),
        KwXor => (25, 26, Xor),
        KwAnd => (30, 31, And),
        Plus => (60, 61, Add),
        Minus => (60, 61, Sub),
        Star => (70, 71, Mul),
        Slash => (70, 71, Div),
        KwDiv => (70, 71, IntDiv),
        KwMod => (70, 71, Mod),
        Caret => (80, 80, Pow),
        _ => return None,
    })
}

// The comparison operators (`< > <= >= == !=`) form a single non-associative band that *chains*
// (see `parse_comparison_chain`) rather than left-folding, so they live here, not in `infix`.
fn comparison_op(kind: TokenKind) -> Option<BinOp> {
    use TokenKind::*;
    Some(match kind {
        EqEq => BinOp::Eq,
        Ne => BinOp::Ne,
        Lt => BinOp::Lt,
        Gt => BinOp::Gt,
        Le => BinOp::Le,
        Ge => BinOp::Ge,
        _ => return None,
    })
}

// Binding power of the comparison band. Looser than additive (60), tighter than the logicals
// (`and`=30); chain operands are parsed just above it so a comparison never swallows another.
const COMPARISON_BP: u8 = 45;

// Binding power of the one-line conditional `e1 if c else e2`. The loosest operator of all — below
// `or` (20) — so `a or b if c else d` is `(a or b) if c else d`. Its else-tail is right-associative
// (the right operand is parsed at this same power), giving `a if p else b if q else c` =
// `a if p else (b if q else c)`. Handled apart from `infix`, like the comparison chain.
const CONDITIONAL_BP: u8 = 10;

// Binding power of the range operators `.. ..< ..>`. Above the comparison band (45) yet below
// additive (60), so `a+1..b-1` is `(a+1)..(b-1)`; the bounds are parsed one power above this, so a
// range never nests directly inside another (`1..2..3` is rejected by sema, not silently chained).
const RANGE_BP: u8 = 50;

// Binding power of `in` membership. It shares the comparison band's looseness (it yields a `Bool`
// like a comparison) and does not chain — its range operand is parsed one power above.
const MEMBERSHIP_BP: u8 = 45;

// The range operator a token introduces, if any.
fn range_kind(kind: TokenKind) -> Option<RangeKind> {
    Some(match kind {
        TokenKind::DotDot => RangeKind::Inclusive,
        TokenKind::DotDotLt => RangeKind::UpExclusive,
        TokenKind::DotDotGt => RangeKind::DownExclusive,
        _ => return None,
    })
}

// Maximum number of arms (the leading `if` plus its `elif`s) in one `if` construct. Unlike nesting,
// an `elif` ladder is parsed iteratively, so it is *not* a stack risk — this is a deliberate sanity
// cap: a construct this wide is far likelier a generation bug than intent.
const MAX_IF_ARMS: usize = 256;

// Right binding power of the prefix operators `-` and `not`: above `*`/`/` (70), below `^` (80),
// so `-a*b` is `(-a)*b` and `-a^b` is `-(a^b)`. `not` shares this level to match C's unary-tight
// `!`, so `not a == b` is `(not a) == b`.
const UNARY_MINUS_BP: u8 = 75;

// Postfix operators `arr[i]` and `obj.member` bind tighter than everything else — their left binding
// power is above exponentiation (80) so `-arr[0]` is `-(arr[0])` and `a^b[0]` is `a^(b[0])`.
const POSTFIX_BP: u8 = 90;

// The "direction" of a comparison operator. A chain of more than one comparison must keep a single
// direction so the relation is transitive and reads across the chain (`a < b <= c`), as in maths.
// `!=` is non-transitive (`a != b != c` is not "all distinct"), so it has no direction and never
// chains.
#[derive(PartialEq)]
enum ChainDirection {
    Ascending,  // < <=
    Descending, // > >=
    Equality,   // ==
}

fn chain_direction(op: BinOp) -> Option<ChainDirection> {
    Some(match op {
        BinOp::Lt | BinOp::Le => ChainDirection::Ascending,
        BinOp::Gt | BinOp::Ge => ChainDirection::Descending,
        BinOp::Eq => ChainDirection::Equality,
        _ => return None,
    })
}

fn comparison_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Gt => ">",
        BinOp::Le => "<=",
        BinOp::Ge => ">=",
        _ => unreachable!("not a comparison operator"),
    }
}

// A chain of more than one comparison must be monotonic: every operator shares one direction
// (all ascending `< <=`, all descending `> >=`, or all `==`), and `!=` never chains. A lone
// comparison is always fine — including `!=`.
fn check_monotonic(operators: &[BinOp]) -> Result<(), ParseErrorKind> {
    if operators.len() < 2 {
        return Ok(());
    }
    let first = operators[0];
    let direction = chain_direction(first).ok_or_else(|| {
        ParseErrorKind::Unexpected(format!(
            "Cannot chain `{}`; it is not transitive.",
            comparison_symbol(first)
        ))
    })?;
    for &op in &operators[1..] {
        match chain_direction(op) {
            None => {
                return Err(ParseErrorKind::Unexpected(format!(
                    "Cannot chain `{}`; it is not transitive.",
                    comparison_symbol(op)
                )));
            }
            Some(op_direction) if op_direction != direction => {
                return Err(ParseErrorKind::Unexpected(format!(
                    "Cannot chain `{}` with `{}`.",
                    comparison_symbol(first),
                    comparison_symbol(op)
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Literal converters
// ---------------------------------------------------------------------------

// Convert a lexically-valid integer literal to its value, rejecting anything that does not fit in
// an `i64` (a too-large decimal, an over-long hex/binary string, or an overflowing `mantissa*10^exp`)
// rather than panicking.
fn parse_int(text: &str) -> Result<i64, ParseErrorKind> {
    let out_of_range =
        || ParseErrorKind::Unexpected(format!("Integer literal `{text}` is out of range."));
    let digits: String = text.chars().filter(|&ch| ch != '_').collect();
    if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        return i64::from_str_radix(hex, 16).map_err(|_| out_of_range());
    }
    if let Some(binary) = digits
        .strip_prefix("0b")
        .or_else(|| digits.strip_prefix("0B"))
    {
        return i64::from_str_radix(binary, 2).map_err(|_| out_of_range());
    }
    if let Some(pos) = digits.find(['e', 'E']) {
        let mantissa: i64 = digits[..pos].parse().map_err(|_| out_of_range())?;
        let exponent: u32 = digits[pos + 1..].parse().map_err(|_| out_of_range())?;
        return 10i64
            .checked_pow(exponent)
            .and_then(|factor| mantissa.checked_mul(factor))
            .ok_or_else(out_of_range);
    }
    digits.parse().map_err(|_| out_of_range())
}

fn parse_float(text: &str) -> f64 {
    let digits: String = text.chars().filter(|&ch| ch != '_').collect();
    digits.parse().unwrap()
}

impl<'src> Parser<'src> {
    // -------------------------------------------------------------------------
    // If-expression
    // -------------------------------------------------------------------------

    // `if <cond> <block> (elif <cond> <block>)* (else <block>)?` — the block-form if-expression.
    fn parse_if(&mut self) -> Result<ExprId, ParseErrorKind> {
        let start = self.peek().span();
        self.advance(); // 'if'
        let cond = self.parse_expr(0)?;
        let body = self.parse_block()?;
        let mut arms = vec![IfArm { cond, body }];
        let mut else_block = None;
        loop {
            match self.peek().kind {
                TokenKind::KwElif => {
                    self.advance();
                    let cond = self.parse_expr(0)?;
                    let body = self.parse_block()?;
                    arms.push(IfArm { cond, body });
                    if arms.len() > MAX_IF_ARMS {
                        return Err(ParseErrorKind::TooManyArms(format!(
                            "Excessive number of if-elif constructs. The maximum is {MAX_IF_ARMS}."
                        )));
                    }
                }
                TokenKind::KwElse => {
                    self.advance();
                    else_block = Some(self.parse_block()?);
                    break;
                }
                _ => break,
            }
        }
        let span = self.span_from(start);
        Ok(self.ast.push(Node::If { arms, else_block }, span))
    }

    // Tail of the one-line conditional `then_val if cond else else_val`, entered at `if` with
    // `then_val` already parsed. `start_col` is the column where the whole expression began; a
    // wrapped `else` (on its own line) must align to it.
    fn parse_conditional(
        &mut self,
        then_val: ExprId,
        start_col: u32,
    ) -> Result<ExprId, ParseErrorKind> {
        self.advance(); // 'if'
        let cond = self.parse_expr(0)?;
        // `else` may sit on the next line. Skip the continuation's layout tokens, recording any
        // `Indent` so the enclosing block ignores its later closing `Dedent`.
        let mut wrapped = false;
        while matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
        ) {
            if self.peek().kind == TokenKind::Indent {
                self.pending_dedents += 1;
            }
            wrapped = true;
            self.pos += 1;
        }
        if self.peek().kind != TokenKind::KwElse {
            return Err(ParseErrorKind::Unexpected(
                "Expected `else` in a conditional expression.".into(),
            ));
        }
        if wrapped && self.peek().col != start_col {
            return Err(ParseErrorKind::Layout(format!(
                "Continuation `else` at column {} must align to the conditional's column {}.",
                self.peek().col,
                start_col
            )));
        }
        self.advance(); // 'else'
        let else_val = self.parse_expr(CONDITIONAL_BP)?;
        let then_block = Block {
            stmts: Vec::new(),
            result: Some(then_val),
        };
        let else_block = Block {
            stmts: Vec::new(),
            result: Some(else_val),
        };
        let span = self.joined_span(then_val, else_val);
        Ok(self.ast.push(
            Node::If {
                arms: vec![IfArm {
                    cond,
                    body: then_block,
                }],
                else_block: Some(else_block),
            },
            span,
        ))
    }

    // -------------------------------------------------------------------------
    // Pratt expression loop
    // -------------------------------------------------------------------------

    // Precedence-climbing: parse a prefix, then fold operators binding at or above `min_bp`. The
    // chaining bands (conditional, comparison, range, `in`) are handled explicitly before the
    // `infix` binding-power table.
    pub(super) fn parse_expr(&mut self, min_bp: u8) -> Result<ExprId, ParseErrorKind> {
        self.enter_nesting()?;
        let start_col = self.peek().col;
        let mut lhs = self.parse_prefix()?;
        loop {
            // A block construct (a multi-line `if`) ends at its own newline or dedent; whatever
            // follows begins the next statement, so it continues nothing — not even an `if`.
            if matches!(
                self.tokens[self.pos - 1].kind,
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
            ) {
                break;
            }
            // The one-line conditional `lhs if c else e` is the loosest operator and chains right;
            // like the comparison band it sits outside the `infix` table.
            if self.peek().kind == TokenKind::KwIf && CONDITIONAL_BP >= min_bp {
                lhs = self.parse_conditional(lhs, start_col)?;
                continue;
            }
            // The comparison band chains rather than left-folds, so it is handled apart from the
            // `infix` binding-power loop.
            if comparison_op(self.peek().kind).is_some() && COMPARISON_BP >= min_bp {
                lhs = self.parse_comparison_chain(lhs)?;
                continue;
            }
            // A range operator turns the operand so far into the range's `start`; like the
            // comparison band, its result is not an ordinary `Bin`, so it lives outside `infix`.
            if let Some(kind) = range_kind(self.peek().kind)
                && RANGE_BP >= min_bp
            {
                lhs = self.parse_range_tail(lhs, kind)?;
                continue;
            }
            // `value in range` — membership, yielding `Bool`.
            if self.peek().kind == TokenKind::KwIn && MEMBERSHIP_BP >= min_bp {
                self.advance(); // 'in'
                let range = self.parse_expr(MEMBERSHIP_BP + 1)?;
                let span = self.joined_span(lhs, range);
                lhs = self.ast.push(Node::Membership { value: lhs, range }, span);
                continue;
            }
            // Postfix `lhs[…]` — 1D element/slice, or 2D `lhs[row_sel, col_sel]`.
            if self.peek().kind == TokenKind::LBracket && POSTFIX_BP >= min_bp {
                self.advance(); // '['
                let row_or_index = self.parse_dim_selector()?;
                if self.peek().kind == TokenKind::Comma {
                    self.advance(); // ','
                    let col = self.parse_dim_selector()?;
                    self.expect(TokenKind::RBracket)?;
                    let span = self.span_from(self.ast.span_of(lhs));
                    lhs = self.ast.push(
                        Node::Index2D {
                            matrix: lhs,
                            row: row_or_index,
                            col,
                        },
                        span,
                    );
                } else {
                    self.expect(TokenKind::RBracket)?;
                    let span = self.span_from(self.ast.span_of(lhs));
                    lhs = self.ast.push(
                        Node::Index {
                            array: lhs,
                            index: row_or_index,
                        },
                        span,
                    );
                }
                continue;
            }
            // Postfix `lhs.member` — built-in member access (`.len`, etc.).
            if self.peek().kind == TokenKind::Dot && POSTFIX_BP >= min_bp {
                self.advance(); // '.'
                let member_name = self.expect(TokenKind::Identifier)?.text;
                let member = self.ast.intern(member_name);
                let span = self.span_from(self.ast.span_of(lhs));
                lhs = self.ast.push(
                    Node::Member {
                        object: lhs,
                        member,
                    },
                    span,
                );
                continue;
            }
            let Some((left_bp, right_bp, op)) = infix(self.peek().kind) else {
                break;
            };
            if left_bp < min_bp {
                break;
            }
            self.advance();
            let rhs = self.parse_expr(right_bp)?;
            let span = self.joined_span(lhs, rhs);
            lhs = self.ast.push(Node::Bin { op, lhs, rhs }, span);
        }
        self.depth -= 1;
        Ok(lhs)
    }

    // Parse `first op1 e1 op2 e2 …` (`first` already parsed) and desugar it to the `and` of its
    // adjacent comparisons: `a < b < c` becomes `(a < b) and (b < c)`, with the middle operand
    // shared. A chain of one comparison is just that comparison — no `and` is introduced.
    fn parse_comparison_chain(&mut self, first: ExprId) -> Result<ExprId, ParseErrorKind> {
        let mut prev = first;
        let mut operators: Vec<BinOp> = Vec::new();
        let mut result: Option<ExprId> = None;
        while let Some(op) = comparison_op(self.peek().kind) {
            self.advance();
            // Operands bind just above the band so a following comparison starts a new link
            // rather than nesting inside this one.
            let next = self.parse_expr(COMPARISON_BP + 1)?;
            let comparison_span = self.joined_span(prev, next);
            let comparison = self.ast.push(
                Node::Bin {
                    op,
                    lhs: prev,
                    rhs: next,
                },
                comparison_span,
            );
            result = Some(match result {
                None => comparison,
                Some(accumulated) => {
                    // The desugared `and` covers the whole chain parsed so far, not the link that
                    // closed it: `a < b < c` reports as `a < b < c`.
                    let span = self.joined_span(accumulated, comparison);
                    self.ast.push(
                        Node::Bin {
                            op: BinOp::And,
                            lhs: accumulated,
                            rhs: comparison,
                        },
                        span,
                    )
                }
            });
            operators.push(op);
            prev = next;
        }
        check_monotonic(&operators)?;
        Ok(result.expect("a chain is only started when a comparison operator is next"))
    }

    // Tail of a range, entered at the range operator with `start` already parsed. The stop bound
    // (and the optional `:step`) bind one power above `RANGE_BP`, so neither swallows a following
    // range, comparison, or `in`.
    fn parse_range_tail(
        &mut self,
        start: ExprId,
        kind: RangeKind,
    ) -> Result<ExprId, ParseErrorKind> {
        self.advance(); // '..' / '..<' / '..>'
        let stop = self.parse_expr(RANGE_BP + 1)?;
        let step = if self.peek().kind == TokenKind::Colon {
            self.advance(); // ':'
            Some(self.parse_expr(RANGE_BP + 1)?)
        } else {
            None
        };
        // Through the step when there is one, so `1..10:2` covers the step rather than stopping
        // at the stop bound.
        let span = self.joined_span(start, step.unwrap_or(stop));
        Ok(self.ast.push(
            Node::Range {
                start,
                stop,
                step,
                kind,
            },
            span,
        ))
    }

    // -------------------------------------------------------------------------
    // Prefix, primary, and calls
    // -------------------------------------------------------------------------

    // A prefix operator (`-` / `not`) applied to an operand, or else a primary.
    fn parse_prefix(&mut self) -> Result<ExprId, ParseErrorKind> {
        let op = match self.peek().kind {
            TokenKind::Minus => UnOp::Neg,
            TokenKind::KwNot => UnOp::Not,
            _ => return self.parse_primary(),
        };
        let start = self.peek().span();
        self.advance();
        let operand = self.parse_expr(UNARY_MINUS_BP)?;
        let span = self.span_from(start);
        Ok(self.ast.push(Node::Unary { op, operand }, span))
    }

    // An atom: a literal, a name or `::global`, a parenthesised expression, a call, or a block-form
    // `if`.
    fn parse_primary(&mut self) -> Result<ExprId, ParseErrorKind> {
        match self.peek().kind {
            // Not consumed, so the error lands on the `return` itself.
            TokenKind::KwReturn => Err(ParseErrorKind::Coded(
                DiagnosticCode::ReturnAsValue,
                "Return cannot be used as a value.".into(),
            )),
            TokenKind::KwBreak => Err(ParseErrorKind::Coded(
                DiagnosticCode::BreakAsValue,
                "Break cannot be used as a value.".into(),
            )),
            TokenKind::KwContinue => Err(ParseErrorKind::Coded(
                DiagnosticCode::ContinueAsValue,
                "Continue cannot be used as a value.".into(),
            )),
            TokenKind::Int => {
                let token = self.advance();
                let value = parse_int(token.text)?;
                Ok(self.ast.push(Node::Int(value), token.span()))
            }
            TokenKind::Float => {
                let token = self.advance();
                let value = parse_float(token.text);
                Ok(self.ast.push(Node::Float(value), token.span()))
            }
            TokenKind::KwTrue => {
                let token = self.advance();
                Ok(self.ast.push(Node::Bool(true), token.span()))
            }
            TokenKind::KwFalse => {
                let token = self.advance();
                Ok(self.ast.push(Node::Bool(false), token.span()))
            }
            TokenKind::Str => {
                // Strip the matching quotes, then auto-dedent: the interior may span lines.
                let token = self.advance();
                let text = token.text;
                let content = dedent(&text[1..text.len() - 1]);
                let str_id = self.ast.push_string_literal(content);
                Ok(self.ast.push(Node::Str(str_id), token.span()))
            }
            TokenKind::FStr => {
                // Strip the leading `f` and the matching quotes, then split into segments.
                let token = self.advance();
                let text = token.text;
                let content = &text[2..text.len() - 1];
                let segments = self.parse_fstring_segments(content)?;
                Ok(self.ast.push(Node::FStr { segments }, token.span()))
            }
            TokenKind::Identifier => {
                if self.at(1) == TokenKind::LParen {
                    return self.parse_call();
                }
                let name_token = self.advance();
                let (name, span) = (name_token.text, name_token.span());
                let sym_id = self.ast.intern(name);
                Ok(self.ast.push(Node::Var(sym_id), span))
            }
            TokenKind::ColonColon => {
                let marker = self.advance(); // '::'
                let name_token = self.expect(TokenKind::Identifier)?;
                // The span covers `::name`, which is how the binding is written.
                let span = Span::new(marker.start, name_token.span().end);
                let sym_id = self.ast.intern(name_token.text);
                Ok(self.ast.push(Node::Global(sym_id), span))
            }
            // `if` opening an expression is the block form; the one-line ternary is reached from
            // the `parse_expr` loop instead, after a left operand.
            TokenKind::KwIf => self.parse_if(),
            TokenKind::LParen => {
                self.advance();
                let expr_id = self.parse_expr(0)?;
                self.expect(TokenKind::RParen)?;
                Ok(expr_id)
            }
            TokenKind::LBracket => self.parse_array_or_comprehension(),
            other => Err(ParseErrorKind::Unexpected(format!(
                "Unexpected token {other:?}."
            ))),
        }
    }

    // `[…]` — a 1D array literal or an array comprehension.
    //
    // Literal: `[e0, e1, …]` — a comma-separated list of elements (trailing comma allowed).
    // Comprehension: `[element for var[:type] in source]` — the `for` keyword after the first
    // element is the discriminator. The `:type` annotation promotes the loop variable; without it
    // the variable type defaults to `Int` (the range's native element type).
    fn parse_array_or_comprehension(&mut self) -> Result<ExprId, ParseErrorKind> {
        let start = self.peek().span();
        self.advance(); // '['

        // Empty `[]` is always an error — a zero-length array literal has no deducible element type.
        if self.peek().kind == TokenKind::RBracket {
            return Err(ParseErrorKind::Unexpected(
                "Array literal cannot be empty.".into(),
            ));
        }

        // The column of the first element is the alignment anchor for multi-line matrix rows.
        let anchor_col = self.peek().col;
        let first = self.parse_expr(0)?;

        // Comprehension: `[element for var[:type] in source]`.
        if self.peek().kind == TokenKind::KwFor {
            self.advance(); // 'for'
            let var_token = self.expect(TokenKind::Identifier)?;
            let var = self.ast.intern(var_token.text);
            let var_span = var_token.span();
            let var_type = if self.peek().kind == TokenKind::Colon {
                self.advance(); // ':'
                self.parse_type()?
            } else {
                PinpType::Int
            };
            self.expect(TokenKind::KwIn)?;
            let source = self.parse_expr(0)?;
            self.expect(TokenKind::RBracket)?;
            let span = self.span_from(start);
            return Ok(self.ast.push(
                Node::Comprehension {
                    element: first,
                    var,
                    var_span,
                    var_type,
                    source,
                },
                span,
            ));
        }

        // Array or matrix literal: parse the first row.
        let mut first_row = vec![first];
        while self.peek().kind == TokenKind::Comma {
            self.advance(); // ','
            if self.peek().kind == TokenKind::RBracket {
                break; // trailing comma before `]`
            }
            if self.peek().kind == TokenKind::Semicolon {
                return Err(ParseErrorKind::Unexpected(
                    "Trailing `,` before `;` in matrix row.".into(),
                ));
            }
            first_row.push(self.parse_expr(0)?);
        }

        // Matrix literal: `[r0_e0, …; r1_e0, …; …]` — a `;` follows the first row.
        if self.peek().kind == TokenKind::Semicolon {
            let mut rows = vec![first_row];
            while self.peek().kind == TokenKind::Semicolon {
                let sep_line = self.peek().line;
                self.advance(); // ';'
                if self.peek().kind == TokenKind::RBracket {
                    return Err(ParseErrorKind::Unexpected(
                        "Trailing `;` in matrix literal.".into(),
                    ));
                }
                // A row that begins on a new line must align its first element with row 0.
                if self.peek().line != sep_line && self.peek().col != anchor_col {
                    return Err(ParseErrorKind::Layout(format!(
                        "Matrix row at column {} must align with the first row at column {}.",
                        self.peek().col,
                        anchor_col,
                    )));
                }
                let mut row = vec![self.parse_expr(0)?];
                while self.peek().kind == TokenKind::Comma {
                    self.advance(); // ','
                    if self.peek().kind == TokenKind::RBracket {
                        break; // trailing comma before `]`
                    }
                    if self.peek().kind == TokenKind::Semicolon {
                        return Err(ParseErrorKind::Unexpected(
                            "Trailing `,` before `;` in matrix row.".into(),
                        ));
                    }
                    row.push(self.parse_expr(0)?);
                }
                rows.push(row);
            }
            self.expect(TokenKind::RBracket)?;
            let span = self.span_from(start);
            return Ok(self.ast.push(Node::MatrixLiteral { rows }, span));
        }

        // 1D array literal.
        self.expect(TokenKind::RBracket)?;
        let span = self.span_from(start);
        Ok(self.ast.push(
            Node::ArrayLiteral {
                elements: first_row,
            },
            span,
        ))
    }

    // One dimension selector inside `obj[…, …]`:
    //   `:` immediately followed by `,` or `]` → `Node::FullExtent` (full extent of that dimension)
    //   otherwise → an arbitrary expression (scalar index or range)
    fn parse_dim_selector(&mut self) -> Result<ExprId, ParseErrorKind> {
        if self.peek().kind == TokenKind::Colon
            && matches!(self.at(1), TokenKind::Comma | TokenKind::RBracket)
        {
            let colon = self.advance(); // ':'
            return Ok(self.ast.push(Node::FullExtent, colon.span()));
        }
        self.parse_expr(0)
    }

    // `<name>(<args>)` — a function call.
    fn parse_call(&mut self) -> Result<ExprId, ParseErrorKind> {
        let name_token = self.advance(); // Identifier
        let start = name_token.span();
        let callee = self.ast.intern(name_token.text);
        self.expect(TokenKind::LParen)?;
        let mut args = Vec::new();
        if self.peek().kind != TokenKind::RParen {
            loop {
                args.push(self.parse_expr(0)?);
                match self.peek().kind {
                    TokenKind::Comma => {
                        self.advance();
                    }
                    TokenKind::RParen => break,
                    other => {
                        return Err(ParseErrorKind::Unexpected(format!(
                            "Unexpected token {other:?}."
                        )));
                    }
                }
            }
        }
        self.expect(TokenKind::RParen)?;
        let span = self.span_from(start);
        Ok(self.ast.push(Node::Call { callee, args }, span))
    }

    // Split an f-string's inter-delimiter content into alternating literal/interpolation segments.
    // A `{` opens a `{name}`/`{::name}` hole closed by the next `}`; every other character is literal
    // text. Adjacent holes (and a leading/trailing `{`) emit no empty literal run.
    //
    // The walk is line by line, which is what applies the same auto-dedent a plain literal gets:
    // each line contributes its own text minus the shared indent, joined by the newlines between
    // them. A hole therefore never spans lines — its `}` must arrive on the line that opened it.
    fn parse_fstring_segments(
        &mut self,
        content: &'src str,
    ) -> Result<Vec<FStrSegment>, ParseErrorKind> {
        let lines = content_lines(content);
        let common = common_indent(&lines);
        let mut segments = Vec::new();
        let mut run = String::new();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                run.push('\n');
            }
            let line = &line[strip_count(line, index, common)..];
            self.split_holes(line, &mut run, &mut segments)?;
        }
        if !run.is_empty() {
            segments.push(FStrSegment::Literal(self.ast.push_string_literal(run)));
        }
        Ok(segments)
    }

    // Split one line into literal text and holes. Literal text accumulates into `run` — which may
    // already hold earlier lines — and is flushed as a segment each time a hole interrupts it.
    fn split_holes(
        &mut self,
        line: &'src str,
        run: &mut String,
        segments: &mut Vec<FStrSegment>,
    ) -> Result<(), ParseErrorKind> {
        let bytes = line.as_bytes(); // `{` and `}` are ASCII, so byte scanning is UTF-8-safe
        let mut literal_start = 0;
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'{' => {
                    run.push_str(&line[literal_start..index]);
                    if !run.is_empty() {
                        let text = std::mem::take(run);
                        segments.push(FStrSegment::Literal(self.ast.push_string_literal(text)));
                    }
                    let rest = &line[index + 1..];
                    let close = rest.find('}').ok_or_else(|| {
                        ParseErrorKind::Unexpected("Unterminated `{` in f-string.".into())
                    })?;
                    let place = self.fstring_place(&rest[..close])?;
                    segments.push(FStrSegment::Interp(place));
                    index += 1 + close + 1; // step past the `}`
                    literal_start = index;
                }
                b'}' => {
                    return Err(ParseErrorKind::Unexpected(
                        "Unmatched `}` in f-string.".into(),
                    ));
                }
                _ => index += 1,
            }
        }
        run.push_str(&line[literal_start..]);
        Ok(())
    }

    // Resolve one f-string hole to its [`Place`]. The hole's text is re-lexed — the lexer is the
    // single source of truth for what a name is — so it must tokenise to exactly `name` (a local) or
    // `::name` (a global); anything else (empty, a number, an operator, two names) is a parse error.
    fn fstring_place(&mut self, hole: &'src str) -> Result<Place, ParseErrorKind> {
        let invalid = || {
            ParseErrorKind::Unexpected(format!(
                "Invalid f-string interpolation `{{{hole}}}`; expected a name."
            ))
        };
        // The lexer skips comments, so an unguarded `#` would truncate the hole instead of failing:
        // `{x#note}` would lex to just `x` and silently interpolate it.
        if hole.contains('#') {
            return Err(invalid());
        }
        let tokens = lex(hole).map_err(|error| ParseErrorKind::Lex(error.message))?;
        match tokens.as_slice() {
            [name, eof] if name.kind == TokenKind::Identifier && eof.kind == TokenKind::Eof => {
                Ok(Place::Local(self.ast.intern(name.text)))
            }
            [marker, name, eof]
                if marker.kind == TokenKind::ColonColon
                    && name.kind == TokenKind::Identifier
                    && eof.kind == TokenKind::Eof =>
            {
                Ok(Place::Global(self.ast.intern(name.text)))
            }
            _ => Err(invalid()),
        }
    }
}

// ---------------------------------------------------------------------------
// String literal content: auto-dedent
// ---------------------------------------------------------------------------
//
// A literal may span physical lines, so it can be indented to line up with the code around it. That
// indentation is layout, not value: the run of spaces every continuation line shares comes off.
//
// The first line is exempt — it starts immediately after the opening quote and carries no indent of
// its own. Lines that are nothing but spaces say nothing about the intended indent, so they do not
// constrain the shared prefix, and they come out empty rather than keeping a stray remainder (the
// same normalisation Python's `textwrap.dedent` applies). Tabs are not spaces: pinp's own layout is
// space-based, so a tab is content and a tab-led line simply shares no prefix.

/// Splits a literal's content into lines, dropping the `\r` of any CRLF pair so a file written on
/// Windows yields the same string as one written on Unix. A `\r` anywhere else is content.
fn content_lines(content: &str) -> Vec<&str> {
    let count = content.split('\n').count();
    content
        .split('\n')
        .enumerate()
        .map(|(index, line)| match index + 1 < count {
            true => line.strip_suffix('\r').unwrap_or(line),
            false => line,
        })
        .collect()
}

/// True for a line made of nothing but spaces (including an empty one).
fn is_blank(line: &str) -> bool {
    line.chars().all(|character| character == ' ')
}

/// The number of spaces `line` opens with.
fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The indent shared by every non-blank continuation line — what auto-dedent removes.
fn common_indent(lines: &[&str]) -> usize {
    lines[1..]
        .iter()
        .filter(|line| !is_blank(line))
        .map(|line| leading_spaces(line))
        .min()
        .unwrap_or(0)
}

/// How many leading bytes to drop from the line at `index`.
fn strip_count(line: &str, index: usize, common: usize) -> usize {
    if index == 0 {
        0 // the first line's spacing is content
    } else if is_blank(line) {
        line.len() // whitespace-only: leave the newline, drop the spaces
    } else {
        common.min(leading_spaces(line))
    }
}

/// Applies auto-dedent to a literal's content. Single-line content comes back verbatim: with no
/// continuation lines there is no shared indent to remove.
fn dedent(content: &str) -> String {
    let lines = content_lines(content);
    let common = common_indent(&lines);
    let mut dedented = String::with_capacity(content.len());
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            dedented.push('\n');
        }
        dedented.push_str(&line[strip_count(line, index, common)..]);
    }
    dedented
}
