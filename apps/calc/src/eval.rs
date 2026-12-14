//! Mode-free expression evaluator contract, recursive-descent parser, fakes, and decorators.

use crate::decimal::Decimal;
use crate::expr::{CalcFault, Expression};

/// Maximum parenthesis / unary nesting depth permitted by [`ParsedEvaluator`].
pub const MAX_PAREN_DEPTH: usize = 16;

/// Default fixed capacity of [`RingCalcLog`].
pub const DEFAULT_CALC_LOG_CAP: usize = 16;

/// Small polymorphic contract evaluating one validated [`Expression`] into an exact [`Decimal`].
pub trait Evaluator {
    /// Evaluates `expr` and returns the exact result or a typed [`CalcFault`].
    fn evaluate(&mut self, expr: &Expression) -> Result<Decimal, CalcFault>;
}

/// Mode-free recursive-descent expression evaluator supporting `+`, `-`, `*`, `/`, `%`,
/// right-associative `^`, parentheses `(...)`, exact decimals, and `0x`/`0b` literals.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParsedEvaluator;

impl ParsedEvaluator {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Evaluator for ParsedEvaluator {
    fn evaluate(&mut self, expr: &Expression) -> Result<Decimal, CalcFault> {
        let mut cursor = ParserCursor::new(expr.as_str());
        let value = cursor.parse_expr(0)?;
        cursor.skip_ws();
        if !cursor.is_eof() {
            return match cursor.peek() {
                Some(b')') => Err(CalcFault::UnmatchedParen),
                _ => Err(CalcFault::UnexpectedChar { pos: cursor.pos }),
            };
        }
        Ok(value)
    }
}

/// Deterministic fake [`Evaluator`] for unit tests (Elegant Objects style).
#[derive(Clone, Copy, Debug)]
pub struct FakeEvaluator {
    outcome: Result<Decimal, CalcFault>,
}

impl FakeEvaluator {
    /// Code-free primary constructor returning a fixed outcome for every call.
    #[must_use]
    pub const fn new(outcome: Result<Decimal, CalcFault>) -> Self {
        Self { outcome }
    }
}

impl Evaluator for FakeEvaluator {
    fn evaluate(&mut self, _expr: &Expression) -> Result<Decimal, CalcFault> {
        self.outcome
    }
}

/// Decorator bounding the total number of evaluations permitted in a session.
#[derive(Clone, Copy, Debug)]
pub struct BudgetedEvaluator<E> {
    origin: E,
    remaining: u32,
}

impl<E> BudgetedEvaluator<E> {
    /// Code-free primary constructor wrapping `origin` with a fixed evaluation `budget`.
    #[must_use]
    pub const fn new(origin: E, budget: u32) -> Self {
        Self {
            origin,
            remaining: budget,
        }
    }

    /// Remaining evaluations before [`CalcFault::BudgetExceeded`] is returned.
    #[must_use]
    pub const fn remaining(&self) -> u32 {
        self.remaining
    }
}

impl<E: Evaluator> Evaluator for BudgetedEvaluator<E> {
    fn evaluate(&mut self, expr: &Expression) -> Result<Decimal, CalcFault> {
        if self.remaining == 0 {
            return Err(CalcFault::BudgetExceeded);
        }
        self.remaining -= 1;
        self.origin.evaluate(expr)
    }
}

/// Immutable history record emitted by [`AuditedEvaluator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalcHistoryEntry {
    expression: Expression,
    outcome: Result<Decimal, CalcFault>,
}

impl CalcHistoryEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(expression: Expression, outcome: Result<Decimal, CalcFault>) -> Self {
        Self {
            expression,
            outcome,
        }
    }

    /// Evaluated expression.
    #[must_use]
    pub const fn expression(&self) -> &Expression {
        &self.expression
    }

    /// Resulting [`Decimal`] or [`CalcFault`].
    pub const fn outcome(&self) -> Result<Decimal, CalcFault> {
        self.outcome
    }
}

/// Sink contract recording calculator evaluations (used for audit trails and expression history).
pub trait CalcLog {
    /// Records one completed evaluation.
    fn record(&mut self, entry: CalcHistoryEntry);
}

/// Fixed-capacity, zero-heap ring buffer implementing [`CalcLog`].
#[derive(Clone, Copy, Debug)]
pub struct RingCalcLog<const N: usize = DEFAULT_CALC_LOG_CAP> {
    slots: [Option<CalcHistoryEntry>; N],
    head: usize,
    total: u64,
}

impl<const N: usize> RingCalcLog<N> {
    /// Code-free primary constructor creating an empty ring log.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            head: 0,
            total: 0,
        }
    }

    /// Total number of recorded evaluations (including overwritten entries).
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Number of entries currently retained in the ring (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        if (self.total as usize) < N {
            self.total as usize
        } else {
            N
        }
    }

    /// Returns `true` if no evaluation has been recorded yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Returns the most recently recorded entry, if any.
    #[must_use]
    pub fn latest(&self) -> Option<CalcHistoryEntry> {
        self.recent(0)
    }

    /// Returns the `offset`-th most recently recorded entry (`0` = latest), or `None`.
    #[must_use]
    pub fn recent(&self, offset: usize) -> Option<CalcHistoryEntry> {
        if N == 0 || offset >= self.len() {
            return None;
        }
        let idx = (self.head + N - 1 - (offset % N)) % N;
        self.slots[idx]
    }
}

impl<const N: usize> Default for RingCalcLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CalcLog for RingCalcLog<N> {
    fn record(&mut self, entry: CalcHistoryEntry) {
        self.total = self.total.saturating_add(1);
        if N == 0 {
            return;
        }
        self.slots[self.head] = Some(entry);
        self.head = (self.head + 1) % N;
    }
}

/// Decorator recording every evaluation into a [`CalcLog`].
#[derive(Clone, Copy, Debug)]
pub struct AuditedEvaluator<E, L> {
    origin: E,
    log: L,
}

impl<E, L> AuditedEvaluator<E, L> {
    /// Code-free primary constructor binding `origin` and `log`.
    #[must_use]
    pub const fn new(origin: E, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrows the underlying [`CalcLog`] for inspection.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }

    /// Borrows the wrapped [`Evaluator`].
    #[must_use]
    pub const fn origin(&self) -> &E {
        &self.origin
    }
}

impl<E: Evaluator, L: CalcLog> Evaluator for AuditedEvaluator<E, L> {
    fn evaluate(&mut self, expr: &Expression) -> Result<Decimal, CalcFault> {
        let outcome = self.origin.evaluate(expr);
        self.log.record(CalcHistoryEntry::new(*expr, outcome));
        outcome
    }
}

/// Internal zero-heap cursor parsing one [`Expression`] slice.
struct ParserCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ParserCursor<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// `expr := term (('+' | '-') term)*`
    fn parse_expr(&mut self, depth: usize) -> Result<Decimal, CalcFault> {
        let mut lhs = self.parse_term(depth)?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth)?;
                    lhs = lhs.checked_add(rhs)?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth)?;
                    lhs = lhs.checked_sub(rhs)?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    /// `term := unary (('*' | '/' | '%') unary)*`
    fn parse_term(&mut self, depth: usize) -> Result<Decimal, CalcFault> {
        let mut lhs = self.parse_unary(depth)?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.checked_mul(rhs)?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.checked_div(rhs)?;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.checked_rem(rhs)?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    /// `unary := ('+' | '-') unary | power`
    fn parse_unary(&mut self, depth: usize) -> Result<Decimal, CalcFault> {
        if depth > MAX_PAREN_DEPTH {
            return Err(CalcFault::DepthExceeded);
        }
        self.skip_ws();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary(depth + 1)
            }
            Some(b'-') => {
                self.pos += 1;
                let value = self.parse_unary(depth + 1)?;
                value.checked_neg()
            }
            _ => self.parse_power(depth),
        }
    }

    /// `power := primary ('^' unary)?` (right-associative: `2 ^ 3 ^ 2 == 512`, `-2 ^ 2 == -4`).
    fn parse_power(&mut self, depth: usize) -> Result<Decimal, CalcFault> {
        let base = self.parse_primary(depth)?;
        self.skip_ws();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_unary(depth + 1)?;
            base.checked_pow(exp)
        } else {
            Ok(base)
        }
    }

    /// `primary := '(' expr ')' | literal`
    fn parse_primary(&mut self, depth: usize) -> Result<Decimal, CalcFault> {
        self.skip_ws();
        match self.peek() {
            None => Err(CalcFault::UnexpectedEnd),
            Some(b'(') => {
                if depth >= MAX_PAREN_DEPTH {
                    return Err(CalcFault::DepthExceeded);
                }
                self.pos += 1;
                let value = self.parse_expr(depth + 1)?;
                self.skip_ws();
                if self.peek() != Some(b')') {
                    return Err(CalcFault::UnmatchedParen);
                }
                self.pos += 1;
                Ok(value)
            }
            Some(b'0'..=b'9' | b'.') => self.parse_literal(),
            Some(_) => Err(CalcFault::UnexpectedChar { pos: self.pos }),
        }
    }

    fn parse_literal(&mut self) -> Result<Decimal, CalcFault> {
        let start = self.pos;
        if self.bytes.get(start) == Some(&b'0')
            && matches!(
                self.bytes.get(start + 1),
                Some(b'x' | b'X' | b'b' | b'B')
            )
        {
            self.pos += 2;
            while let Some(b) = self.peek() {
                if b.is_ascii_hexdigit() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        } else {
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() || b == b'.' || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        Decimal::parse(&self.src[start..self.pos])
    }
}
