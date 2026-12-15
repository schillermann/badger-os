//! ADR-001 declarative [`UiTreeSource`] objects, decorators, and live [`CalcSession`] for the
//! mode-free Badger OS calculator.
//!
//! Layout is 100% responsive and compositor-owned (`ResponsiveSplitLayout`):
//! - Wide card (Single-Focus / Fullscreen): Display + tactile 4×5 [`UiNode::ActionGrid`] on the
//!   left, `RECENT` history list on the right.
//! - Narrow card (50/50 2-Slot Split): Display → tactile Keypad → compact `RECENT` stacked
//!   vertically.

use core::fmt;

use badger_compositor::{UiFault, UiNode, UiTree, UiTreeSource, MAX_UI_TEXT_BYTES};

use crate::decimal::Decimal;
use crate::eval::{AuditedEvaluator, Evaluator, ParsedEvaluator, RingCalcLog};
use crate::expr::{Expression, MAX_EXPR_BYTES};

/// Default seed expression shown when the calculator opens with an empty query.
const DEFAULT_EXPRESSION: &str = "42 * 13";

/// Maximum recent history entries emitted by [`RecentHistoryUi`].
const MAX_RECENT_ITEMS: usize = 4;

/// Action ID for clearing the current expression (`C`).
pub const ACTION_CLEAR: u16 = 100;
/// Action ID for committing the current expression to history (`=`).
pub const ACTION_COMMIT: u16 = 101;
/// Action ID for deleting the last character (`<`).
pub const ACTION_BACKSPACE: u16 = 102;
/// Base action ID for inserting an ASCII character (`ACTION_CHAR_BASE + byte`).
pub const ACTION_CHAR_BASE: u16 = 200;

/// Semantic calculator keypad action decoded from a [`UiNode::Action`] ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcAction {
    /// Append one ASCII character to the expression.
    InsertChar(char),
    /// Clear the entire expression.
    Clear,
    /// Remove the last character.
    Backspace,
    /// Evaluate and commit the current expression into `RECENT` history.
    Commit,
}

impl CalcAction {
    /// Encodes a character-insertion key as a stable [`UiNode::Action`] ID.
    #[must_use]
    pub const fn char_id(ch: u8) -> u16 {
        ACTION_CHAR_BASE + ch as u16
    }

    /// Decodes a [`UiNode::Action`] ID back into a typed [`CalcAction`].
    #[must_use]
    pub const fn decode(id: u16) -> Option<Self> {
        match id {
            ACTION_CLEAR => Some(Self::Clear),
            ACTION_COMMIT => Some(Self::Commit),
            ACTION_BACKSPACE => Some(Self::Backspace),
            id if id >= ACTION_CHAR_BASE && id < ACTION_CHAR_BASE + 128 => {
                Some(Self::InsertChar((id - ACTION_CHAR_BASE) as u8 as char))
            }
            _ => None,
        }
    }
}

/// Physical-calculator 4×5 keypad definition `(label, action_id)`.
const KEYPAD_KEYS: [(&str, u16); 20] = [
    ("C", ACTION_CLEAR),
    ("(", CalcAction::char_id(b'(')),
    (")", CalcAction::char_id(b')')),
    ("/", CalcAction::char_id(b'/')),
    ("7", CalcAction::char_id(b'7')),
    ("8", CalcAction::char_id(b'8')),
    ("9", CalcAction::char_id(b'9')),
    ("*", CalcAction::char_id(b'*')),
    ("4", CalcAction::char_id(b'4')),
    ("5", CalcAction::char_id(b'5')),
    ("6", CalcAction::char_id(b'6')),
    ("-", CalcAction::char_id(b'-')),
    ("1", CalcAction::char_id(b'1')),
    ("2", CalcAction::char_id(b'2')),
    ("3", CalcAction::char_id(b'3')),
    ("+", CalcAction::char_id(b'+')),
    ("0", CalcAction::char_id(b'0')),
    (".", CalcAction::char_id(b'.')),
    ("^", CalcAction::char_id(b'^')),
    ("=", ACTION_COMMIT),
];

/// Mode-free declarative calculator UI implementing [`UiTreeSource`] (ADR-001 + ADR-005).
///
/// Emits the expression input, prominent live result heading, and a tactile 4×5
/// [`UiNode::ActionGrid`] (23 nodes total). Compose with [`RecentHistoryUi`] to attach live
/// `RECENT` history (automatically placed in a second column on wide cards by
/// [`badger_compositor::ResponsiveSplitLayout`]).
#[derive(Clone, Copy, Debug)]
pub struct CalculatorUi<'a, E> {
    expression: &'a str,
    evaluator: E,
}

impl<'a, E> CalculatorUi<'a, E> {
    /// Code-free primary constructor binding the expression text and its [`Evaluator`].
    #[must_use]
    pub const fn new(expression: &'a str, evaluator: E) -> Self {
        Self {
            expression,
            evaluator,
        }
    }
}

impl<'a> CalculatorUi<'a, ParsedEvaluator> {
    /// Secondary constructor using the default mode-free [`ParsedEvaluator`].
    #[must_use]
    pub const fn parsed(expression: &'a str) -> Self {
        Self::new(expression, ParsedEvaluator::new())
    }
}

impl Default for CalculatorUi<'static, ParsedEvaluator> {
    fn default() -> Self {
        Self::parsed(DEFAULT_EXPRESSION)
    }
}

impl<E: Evaluator> UiTreeSource for CalculatorUi<'_, E> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let raw = if self.expression.trim().is_empty() {
            DEFAULT_EXPRESSION
        } else {
            self.expression
        };
        let display_expr = clipped(raw);

        let mut out_buf = [0u8; MAX_UI_TEXT_BYTES];
        let output_node =
            match Expression::parse(raw).and_then(|expr| self.evaluator.evaluate(&expr)) {
                Ok(value) => UiNode::heading(format_result(value, &mut out_buf))?,
                Err(fault) => UiNode::text(clipped(fault.label()))?,
            };

        let mut tree = UiTree::empty()
            .with(0, UiNode::input(display_expr, 1)?)?
            .with(0, output_node)?
            .with(0, UiNode::ActionGrid { columns: 4 })?;

        for (label, action) in KEYPAD_KEYS {
            tree = tree.with(1, UiNode::action(label, action)?)?;
        }
        Ok(tree)
    }
}

/// [`UiTreeSource`] decorator appending a `RECENT` [`UiNode::List`] sourced from a
/// [`RingCalcLog`] onto any wrapped calculator UI.
///
/// On wide cards, [`badger_compositor::ResponsiveSplitLayout`] places this trailing `RECENT` list
/// in the right-hand column beside the keypad; on narrow cards, it stacks cleanly below.
#[derive(Clone, Copy, Debug)]
pub struct RecentHistoryUi<'a, S, const N: usize> {
    origin: S,
    log: &'a RingCalcLog<N>,
}

impl<'a, S, const N: usize> RecentHistoryUi<'a, S, N> {
    /// Code-free primary constructor decorating `origin` with `log`.
    #[must_use]
    pub const fn new(origin: S, log: &'a RingCalcLog<N>) -> Self {
        Self { origin, log }
    }
}

impl<S: UiTreeSource, const N: usize> UiTreeSource for RecentHistoryUi<'_, S, N> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let mut tree = self.origin.ui_tree()?;
        tree = tree.with(0, UiNode::list("RECENT")?)?;
        let count = self.log.len().min(MAX_RECENT_ITEMS);
        if count == 0 {
            return tree.with(1, UiNode::text("PRESS = OR ENTER TO SAVE")?);
        }
        for offset in 0..count {
            if let Some(entry) = self.log.recent(offset) {
                let mut line = [0u8; MAX_UI_TEXT_BYTES];
                let text =
                    format_history_line(entry.expression().as_str(), entry.outcome(), &mut line);
                tree = tree.with(1, UiNode::text(text)?)?;
            }
        }
        Ok(tree)
    }
}

/// Live, zero-heap interactive calculator session owning the editable expression buffer and
/// composing [`AuditedEvaluator`] + [`RecentHistoryUi`] decorators.
#[derive(Clone, Copy, Debug)]
pub struct CalcSession<E, const N: usize = 8> {
    buf: [u8; MAX_EXPR_BYTES],
    len: usize,
    evaluator: AuditedEvaluator<E, RingCalcLog<N>>,
}

impl<E: Evaluator + Copy, const N: usize> CalcSession<E, N> {
    /// Code-free primary constructor wrapping `evaluator` in an [`AuditedEvaluator`] + [`RingCalcLog`].
    #[must_use]
    pub const fn new(evaluator: E) -> Self {
        Self {
            buf: [0u8; MAX_EXPR_BYTES],
            len: 0,
            evaluator: AuditedEvaluator::new(evaluator, RingCalcLog::new()),
        }
    }

    /// Secondary constructor seeding the session with an initial expression and immediately
    /// committing valid expressions to `RECENT` history.
    #[must_use]
    pub fn seeded(initial: &str, evaluator: E) -> Self {
        let mut session = Self::new(evaluator);
        session.set_expression(initial);
        if session.len > 0 {
            let _ = session.commit();
        }
        session
    }

    /// Replaces the current expression text (ignoring non-ASCII or overflow bytes).
    pub fn set_expression(&mut self, text: &str) {
        self.clear();
        for ch in text.chars() {
            if is_calc_char(ch) {
                self.push_char(ch);
            }
        }
    }

    /// Current editable expression slice.
    #[must_use]
    pub fn expression(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// Borrows the underlying `RECENT` history log.
    #[must_use]
    pub const fn log(&self) -> &RingCalcLog<N> {
        self.evaluator.log()
    }

    /// Appends one permitted expression character if capacity allows.
    pub fn push_char(&mut self, ch: char) -> bool {
        if !is_calc_char(ch) || self.len >= MAX_EXPR_BYTES {
            return false;
        }
        self.buf[self.len] = ch as u8;
        self.len += 1;
        true
    }

    /// Removes the last character from the expression.
    pub fn backspace(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        true
    }

    /// Clears the current expression.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Evaluates the current expression through the [`AuditedEvaluator`] decorator, recording it
    /// into `RECENT` history.
    pub fn commit(&mut self) -> Result<Decimal, crate::expr::CalcFault> {
        let expr = Expression::parse(self.expression())?;
        self.evaluator.evaluate(&expr)
    }

    /// Applies one decoded [`UiNode::Action`] ID (e.g. from clicking a keypad button).
    pub fn apply_action(&mut self, action_id: u16) -> bool {
        let Some(action) = CalcAction::decode(action_id) else {
            return false;
        };
        match action {
            CalcAction::InsertChar(ch) => self.push_char(ch),
            CalcAction::Clear => {
                self.clear();
                true
            }
            CalcAction::Backspace => self.backspace(),
            CalcAction::Commit => {
                let _ = self.commit();
                true
            }
        }
    }
}

impl<E: Evaluator + Copy, const N: usize> UiTreeSource for CalcSession<E, N> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let expr_str = self.expression();
        let preview = CalculatorUi::new(expr_str, *self.evaluator.origin());
        RecentHistoryUi::new(preview, self.evaluator.log()).ui_tree()
    }
}

const fn is_calc_char(ch: char) -> bool {
    matches!(
        ch,
        '0'..='9'
            | 'a'..='f'
            | 'A'..='F'
            | 'x'
            | 'X'
            | '+'
            | '-'
            | '*'
            | '/'
            | '%'
            | '^'
            | '('
            | ')'
            | '.'
            | ' '
    )
}

fn format_result(value: Decimal, buf: &mut [u8; MAX_UI_TEXT_BYTES]) -> &str {
    buf[0] = b'=';
    buf[1] = b' ';
    let Some(formatted) = value.format_into(&mut buf[2..]) else {
        return "= (overflow)";
    };
    let total = 2 + formatted.len();
    core::str::from_utf8(&buf[..total]).unwrap_or("= ?")
}

fn format_history_line<'b>(
    expr: &str,
    outcome: Result<Decimal, crate::expr::CalcFault>,
    buf: &'b mut [u8; MAX_UI_TEXT_BYTES],
) -> &'b str {
    let mut writer = LineWriter::new(buf);
    match outcome {
        Ok(val) => {
            let _ = fmt::write(&mut writer, format_args!("{expr} = {val}"));
        }
        Err(fault) => {
            let _ = fmt::write(&mut writer, format_args!("{expr}: {}", fault.label()));
        }
    }
    let len = writer.len();
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

struct LineWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> LineWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn len(&self) -> usize {
        self.pos
    }
}

impl fmt::Write for LineWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            let encoded = ch.encode_utf8(&mut tmp).as_bytes();
            if self.pos + encoded.len() > self.buf.len() {
                break;
            }
            self.buf[self.pos..self.pos + encoded.len()].copy_from_slice(encoded);
            self.pos += encoded.len();
        }
        Ok(())
    }
}

/// Longest UTF-8 prefix of `text` fitting a single [`badger_compositor::UiText`].
fn clipped(text: &str) -> &str {
    let mut end = text.len().min(MAX_UI_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
