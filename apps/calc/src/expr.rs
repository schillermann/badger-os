//! Immutable expression text and typed failure value objects.

use core::fmt;

/// Maximum UTF-8 byte length of an [`Expression`].
pub const MAX_EXPR_BYTES: usize = 64;

/// Typed, immutable failure returned by [`crate::Evaluator`] and [`Expression::parse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcFault {
    /// Input expression was empty or contained only whitespace.
    Empty,
    /// Input expression exceeded [`MAX_EXPR_BYTES`].
    TooLong {
        /// Byte length of the rejected input.
        len: usize,
    },
    /// Encountered an unexpected character at byte offset `pos`.
    UnexpectedChar {
        /// Zero-based byte offset in the expression.
        pos: usize,
    },
    /// Expression ended while another operand or operator was required.
    UnexpectedEnd,
    /// Opening `(` had no matching `)` or vice versa.
    UnmatchedParen,
    /// Numeric literal had invalid syntax or too many fractional digits.
    InvalidNumber,
    /// Division or remainder by zero.
    DivisionByZero,
    /// Exponent in `^` was not an exact integer.
    NonIntegerExponent,
    /// Intermediate or final value exceeded [`crate::Decimal`] range.
    Overflow,
    /// Parenthesis nesting exceeded [`crate::MAX_PAREN_DEPTH`].
    DepthExceeded,
    /// Session evaluation budget in [`crate::BudgetedEvaluator`] was exhausted.
    BudgetExceeded,
}

impl CalcFault {
    /// Short, user-facing diagnostic label fitting a single compositor [`badger_compositor::UiText`].
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Empty => "Enter an expression",
            Self::TooLong { .. } => "Expression too long",
            Self::UnexpectedChar { .. } => "Unexpected character",
            Self::UnexpectedEnd => "Incomplete expression",
            Self::UnmatchedParen => "Unmatched parenthesis",
            Self::InvalidNumber => "Invalid number",
            Self::DivisionByZero => "Division by zero",
            Self::NonIntegerExponent => "Exponent must be an integer",
            Self::Overflow => "Number overflow",
            Self::DepthExceeded => "Too many nested parentheses",
            Self::BudgetExceeded => "Evaluation budget exceeded",
        }
    }
}

impl fmt::Display for CalcFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Immutable, validated calculator expression stored in a fixed-capacity buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expression {
    bytes: [u8; MAX_EXPR_BYTES],
    len: u8,
}

impl Expression {
    /// Code-free primary constructor from pre-validated buffer and length.
    const fn from_parts(bytes: [u8; MAX_EXPR_BYTES], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor validating that `text` is non-empty and fits [`MAX_EXPR_BYTES`].
    ///
    /// Rejects overly long input rather than silently truncating it.
    pub fn parse(text: &str) -> Result<Self, CalcFault> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(CalcFault::Empty);
        }
        let raw = trimmed.as_bytes();
        if raw.len() > MAX_EXPR_BYTES {
            return Err(CalcFault::TooLong { len: raw.len() });
        }
        let mut bytes = [0u8; MAX_EXPR_BYTES];
        bytes[..raw.len()].copy_from_slice(raw);
        Ok(Self::from_parts(bytes, raw.len() as u8))
    }

    /// Borrows the validated UTF-8 expression text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }

    /// Byte length of the stored expression.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Always `false` for validated expressions, provided for idiomatic symmetry with [`Self::len`].
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
