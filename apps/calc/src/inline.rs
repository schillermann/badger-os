//! Isolated calculator [`InlineAnswerSource`] decorators and [`ValidExpression`] value object.
//!
//! All math parsing and evaluation stays strictly inside `badger-calc`; the trusted
//! `badger-intent` surface only sees the resulting [`InlineAnswer`] through the polymorphic
//! [`InlineAnswerSource`] contract.

use badger_intent::{
    ChainedInlineSource, InlineAnswer, InlineAnswerSource, IntentKind, PrefixedInlineSource,
    MAX_PROPOSAL_LABEL_BYTES,
};

use crate::decimal::Decimal;
use crate::eval::{BudgetedEvaluator, Evaluator, ParsedEvaluator};
use crate::expr::{CalcFault, Expression};

/// Leading bilingual calculator trigger words handled by [`PrefixedInlineSource`].
const CALC_TRIGGERS: &[&str] = &[
    "taschenrechner",
    "calculator",
    "berechnen",
    "calculate",
    "rechner",
    "rechnen",
    "calc",
];

/// Immutable, already-parsed and evaluated calculator expression.
///
/// Makes invalid calculator seeds (such as `"calc"` or `"Local Action"`) unrepresentable at the
/// type level: a [`ValidExpression`] can only be constructed when [`Expression::parse`] and
/// [`Evaluator::evaluate`] both succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidExpression {
    expr: Expression,
    value: Decimal,
}

impl ValidExpression {
    /// Code-free primary constructor from a pre-validated expression and its exact result.
    #[must_use]
    pub const fn from_parts(expr: Expression, value: Decimal) -> Self {
        Self { expr, value }
    }

    /// Secondary constructor parsing and evaluating `input` without lossy character stripping.
    pub fn evaluate<E: Evaluator>(input: &str, evaluator: &mut E) -> Result<Self, CalcFault> {
        let expr = Expression::parse(input)?;
        let value = evaluator.evaluate(&expr)?;
        Ok(Self::from_parts(expr, value))
    }

    /// Validated [`Expression`] text buffer.
    #[must_use]
    pub const fn expression(&self) -> &Expression {
        &self.expr
    }

    /// Borrows the validated expression text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.expr.as_str()
    }

    /// Exact [`Decimal`] result of evaluating this expression.
    #[must_use]
    pub const fn value(self) -> Decimal {
        self.value
    }
}

/// Immutable `"= <value>"` formatted decimal label shared by [`CalcInlineAnswer`] and
/// [`crate::CalculatorUi`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EqualsLabel {
    bytes: [u8; MAX_PROPOSAL_LABEL_BYTES],
    len: usize,
}

impl EqualsLabel {
    const fn from_parts(bytes: [u8; MAX_PROPOSAL_LABEL_BYTES], len: usize) -> Self {
        Self { bytes, len }
    }

    pub(crate) fn of(value: Decimal) -> Self {
        let mut bytes = [0u8; MAX_PROPOSAL_LABEL_BYTES];
        bytes[0] = b'=';
        bytes[1] = b' ';
        let len = match value.format_into(&mut bytes[2..]) {
            Some(formatted) => 2 + formatted.len(),
            None => {
                let fallback = b"= (overflow)";
                bytes[..fallback.len()].copy_from_slice(fallback);
                fallback.len()
            }
        };
        Self::from_parts(bytes, len)
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("= ?")
    }
}

/// Base [`InlineAnswerSource`] evaluating any valid [`ValidExpression`] via `evaluator`.
#[derive(Clone, Copy, Debug)]
struct DirectCalcAnswer<E> {
    evaluator: E,
}

impl<E> DirectCalcAnswer<E> {
    const fn new(evaluator: E) -> Self {
        Self { evaluator }
    }
}

impl<E: Evaluator + Copy> InlineAnswerSource for DirectCalcAnswer<E> {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        let mut eval = self.evaluator;
        let valid = ValidExpression::evaluate(query, &mut eval).ok()?;
        let label = EqualsLabel::of(valid.value());
        Some(InlineAnswer::new(
            IntentKind::CalculatorOpen,
            label.as_str(),
            valid.as_str(),
        ))
    }
}

/// [`InlineAnswerSource`] decorator gating `origin` so bare numbers without arithmetic operators
/// or `0x`/`0b` radix prefixes (e.g. `"2026"`) do not hijack general search queries.
#[derive(Clone, Copy, Debug)]
struct MathSyntaxGate<S> {
    origin: S,
}

impl<S> MathSyntaxGate<S> {
    const fn new(origin: S) -> Self {
        Self { origin }
    }

    fn admits(&self, query: &str) -> bool {
        let bytes = query.trim().as_bytes();
        let has_radix = bytes
            .windows(2)
            .any(|w| matches!(w, [b'0', b'x' | b'X' | b'b' | b'B']));
        let has_operator = bytes
            .iter()
            .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'(' | b')'));
        has_radix || has_operator
    }
}

impl<S: InlineAnswerSource> InlineAnswerSource for MathSyntaxGate<S> {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        if !self.admits(query) {
            return None;
        }
        self.origin.answer(query)
    }
}

/// Isolated [`InlineAnswerSource`] composing [`PrefixedInlineSource`] and [`MathSyntaxGate`]
/// around [`DirectCalcAnswer`] so both explicit (`"calc 42"`, `"rechner 0xFF + 1"`) and direct
/// (`"42 * 13"`, `"0xFF"`) arithmetic queries produce live 1-line previews inside `badger-calc`.
#[derive(Clone, Copy, Debug)]
pub struct CalcInlineAnswer<E> {
    evaluator: E,
}

impl<E> CalcInlineAnswer<E> {
    /// Code-free primary constructor binding the polymorphic [`Evaluator`].
    #[must_use]
    pub const fn new(evaluator: E) -> Self {
        Self { evaluator }
    }
}

impl<E: Evaluator + Copy> InlineAnswerSource for CalcInlineAnswer<E> {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        let direct = DirectCalcAnswer::new(self.evaluator);
        let composed = ChainedInlineSource::new(
            PrefixedInlineSource::new(direct, CALC_TRIGGERS),
            MathSyntaxGate::new(direct),
        );
        composed.answer(query)
    }
}

/// Named envelope encapsulating a step-budgeted [`CalcInlineAnswer`] over [`ParsedEvaluator`] so
/// intent surfaces avoid stacking `CalcInlineAnswer<BudgetedEvaluator<ParsedEvaluator>>` (`R15`).
#[derive(Clone, Copy, Debug)]
pub struct BudgetedCalcAnswer {
    inner: CalcInlineAnswer<BudgetedEvaluator<ParsedEvaluator>>,
}

impl BudgetedCalcAnswer {
    const fn from_inner(inner: CalcInlineAnswer<BudgetedEvaluator<ParsedEvaluator>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor bounding evaluation of [`ParsedEvaluator`] to `budget` operations.
    #[must_use]
    pub const fn new(budget: u32) -> Self {
        Self::from_inner(CalcInlineAnswer::new(BudgetedEvaluator::new(
            ParsedEvaluator::new(),
            budget,
        )))
    }
}

impl InlineAnswerSource for BudgetedCalcAnswer {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        self.inner.answer(query)
    }
}
