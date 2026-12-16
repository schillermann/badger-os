//! Mode-free, exact-decimal, declarative-UI calculator for Badger OS in Elegant Objects style:
//! - Immutable value objects: [`Decimal`] (exact 9-decimal fixed-point, zero IEEE-754 drift),
//!   [`Expression`] (bounded input text), [`CalcFault`] (typed evaluation failures),
//!   [`CalcHistoryEntry`].
//! - Small polymorphic contracts: [`Evaluator`] and [`CalcLog`].
//! - Concrete implementations & fakes: [`ParsedEvaluator`] (single mode-free expression grammar
//!   with standard precedence, parentheses, and `0x`/`0b` literals), [`FakeEvaluator`],
//!   [`RingCalcLog`].
//! - Composable decorators: [`BudgetedEvaluator`] and [`AuditedEvaluator`].
//! - ADR-001 declarative UI projection: [`CalculatorUi`] implementing
//!   [`badger_compositor::UiTreeSource`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![no_std]
#![forbid(unsafe_code)]

mod decimal;
mod eval;
mod expr;
mod inline;
mod ui;

pub use decimal::{Decimal, DECIMAL_SCALE};
pub use eval::{
    AuditedEvaluator, BudgetedEvaluator, CalcHistoryEntry, CalcLog, Evaluator, FakeEvaluator,
    ParsedEvaluator, RingCalcLog, DEFAULT_CALC_LOG_CAP, MAX_PAREN_DEPTH,
};
pub use expr::{CalcFault, Expression, MAX_EXPR_BYTES};
pub use inline::{CalcInlineAnswer, ValidExpression};
pub use ui::{
    CalcAction, CalcSession, CalculatorUi, RecentHistoryUi, ACTION_BACKSPACE, ACTION_CHAR_BASE,
    ACTION_CLEAR, ACTION_COMMIT,
};

#[cfg(test)]
mod tests {
    use badger_compositor::{
        BoundedUiTree, CapabilityGatedUiTree, FrozenUiTree, HeadedUiTree, Rect,
        ResponsiveSplitLayout, SurfaceGrant, TextScale, UiGeometry, UiLayout, UiLimits, UiNode,
        UiText, UiTreeSource,
    };

    use super::*;

    fn eval(input: &str) -> Result<Decimal, CalcFault> {
        let expr = Expression::parse(input)?;
        ParsedEvaluator::new().evaluate(&expr)
    }

    #[test]
    fn exact_decimal_avoids_ieee754_drift() {
        let sum = eval("0.1 + 0.2").unwrap();
        assert_eq!(sum, Decimal::parse("0.3").unwrap());
        let mut buf = [0u8; 32];
        assert_eq!(sum.format_into(&mut buf), Some("0.3"));
    }

    #[test]
    fn mode_free_precedence_parentheses_and_power() {
        assert_eq!(eval("42 * 13").unwrap(), Decimal::from_i64(546));
        assert_eq!(eval("2 + 3 * 4").unwrap(), Decimal::from_i64(14));
        assert_eq!(eval("(2 + 3) * 4").unwrap(), Decimal::from_i64(20));
        assert_eq!(eval("2 ^ 3 ^ 2").unwrap(), Decimal::from_i64(512));
        assert_eq!(eval("-2 ^ 2").unwrap(), Decimal::from_i64(-4));
        assert_eq!(eval("(-2) ^ 2").unwrap(), Decimal::from_i64(4));
        assert_eq!(eval("2 ^ -2").unwrap(), Decimal::parse("0.25").unwrap());
        assert_eq!(eval("17 % 5").unwrap(), Decimal::from_i64(2));
    }

    #[test]
    fn mode_free_hex_and_binary_literals_work_without_mode_switch() {
        assert_eq!(eval("0xFF + 1").unwrap(), Decimal::from_i64(256));
        assert_eq!(eval("0b1010 * 3").unwrap(), Decimal::from_i64(30));
        assert_eq!(
            eval("0x10 + 0b0100 + 2.5").unwrap(),
            Decimal::parse("22.5").unwrap()
        );
    }

    #[test]
    fn typed_faults_cover_invalid_inputs_and_bounds() {
        assert_eq!(eval("   ").unwrap_err(), CalcFault::Empty);
        assert_eq!(eval("1 / 0").unwrap_err(), CalcFault::DivisionByZero);
        assert_eq!(eval("1 % 0").unwrap_err(), CalcFault::DivisionByZero);
        assert_eq!(eval("(1 + 2").unwrap_err(), CalcFault::UnmatchedParen);
        assert_eq!(eval("1 + 2)").unwrap_err(), CalcFault::UnmatchedParen);
        assert_eq!(eval("2 ^ 0.5").unwrap_err(), CalcFault::NonIntegerExponent);
        assert_eq!(
            eval("(((((((((((((((((1)))))))))))))))))").unwrap_err(),
            CalcFault::DepthExceeded
        );
        assert_eq!(
            Expression::parse("1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1+1")
                .unwrap_err(),
            CalcFault::TooLong { len: 65 }
        );
    }

    #[test]
    fn budgeted_and_audited_decorators_compose_with_fake_evaluator() {
        let fake = FakeEvaluator::new(Ok(Decimal::from_i64(99)));
        let budgeted = BudgetedEvaluator::new(fake, 1);
        let mut audited = AuditedEvaluator::new(budgeted, RingCalcLog::<4>::new());

        let expr = Expression::parse("1 + 1").unwrap();
        assert_eq!(audited.evaluate(&expr), Ok(Decimal::from_i64(99)));
        assert_eq!(audited.evaluate(&expr), Err(CalcFault::BudgetExceeded));

        assert_eq!(audited.log().total(), 2);
        assert_eq!(audited.log().len(), 2);
        assert_eq!(
            audited.log().latest(),
            Some(CalcHistoryEntry::new(expr, Err(CalcFault::BudgetExceeded)))
        );
    }

    #[test]
    fn calculator_ui_passes_compositor_stack_for_valid_and_invalid_expressions() {
        let title = UiText::parse("Calculator").unwrap();

        let ok_tree = CapabilityGatedUiTree::new(
            BoundedUiTree::new(
                FrozenUiTree::new(HeadedUiTree::new(CalculatorUi::parsed("42 * 13"), title)),
                UiLimits::compositor_default(),
            ),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree()
        .unwrap();
        assert_eq!(
            ok_tree.get(0).unwrap().node(),
            UiNode::heading("Calculator").unwrap()
        );
        assert_eq!(
            ok_tree.get(1).unwrap().node(),
            UiNode::input("42 * 13", 1).unwrap()
        );
        assert_eq!(
            ok_tree.get(2).unwrap().node(),
            UiNode::heading("= 546").unwrap()
        );
        assert_eq!(
            ok_tree.get(3).unwrap().node(),
            UiNode::ActionGrid { columns: 4 }
        );
        assert_eq!(ok_tree.media_count(), 0);

        let err_tree = CapabilityGatedUiTree::new(
            BoundedUiTree::new(
                FrozenUiTree::new(HeadedUiTree::new(CalculatorUi::parsed("1 / 0"), title)),
                UiLimits::compositor_default(),
            ),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree()
        .unwrap();
        assert_eq!(
            err_tree.get(2).unwrap().node(),
            UiNode::text("Division by zero").unwrap()
        );
    }

    #[test]
    fn calc_session_and_responsive_split_layout_adapt_between_narrow_and_wide_cards() {
        let mut session = CalcSession::<_, 8>::seeded(
            "42 * 13",
            BudgetedEvaluator::new(ParsedEvaluator::new(), 64),
        );
        assert!(session.apply_action(ACTION_CLEAR));
        assert!(session.apply_action(CalcAction::char_id(b'2')));
        assert!(session.apply_action(CalcAction::char_id(b'^')));
        assert!(session.apply_action(CalcAction::char_id(b'8')));
        assert_eq!(session.commit(), Ok(Decimal::from_i64(256)));

        let tree = CapabilityGatedUiTree::new(
            BoundedUiTree::new(FrozenUiTree::new(session), UiLimits::compositor_default()),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree()
        .unwrap();

        let recent_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::List(t) if t.as_str() == "RECENT"))
            .expect("RECENT list present");
        let grid_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::ActionGrid { .. }))
            .expect("ActionGrid present");

        // Narrow card (50/50 split): stacked vertically, no divider.
        let narrow_body = Rect::new(0, 0, 320, 420);
        let narrow = ResponsiveSplitLayout::new(
            UiLayout::with_scale(&tree, narrow_body, TextScale::Standard),
            &tree,
            narrow_body,
            TextScale::Standard,
        );
        assert_eq!(narrow.split_divider_x(), None);
        let narrow_rects = narrow.rects();
        assert!(
            narrow_rects.get(recent_idx).unwrap().y()
                >= narrow_rects.get(grid_idx).unwrap().bottom()
        );

        // Wide card (Single-Focus): 2-column split, RECENT positioned to the right of the keypad.
        let wide_body = Rect::new(0, 0, 680, 420);
        let wide = ResponsiveSplitLayout::new(
            UiLayout::with_scale(&tree, wide_body, TextScale::Standard),
            &tree,
            wide_body,
            TextScale::Standard,
        );
        let div_x = wide
            .split_divider_x()
            .expect("wide card enables split divider");
        let wide_rects = wide.rects();
        assert!(wide_rects.get(grid_idx).unwrap().right() < div_x);
        assert!(wide_rects.get(recent_idx).unwrap().x() > div_x);
        assert_eq!(
            wide_rects.get(recent_idx).unwrap().y(),
            wide_rects.get(0).unwrap().y()
        );
    }

    #[test]
    fn calc_session_ui_tree_uses_injected_polymorphic_evaluator() {
        let mut session =
            CalcSession::<_, 4>::seeded("1 + 1", FakeEvaluator::new(Ok(Decimal::from_i64(777))));
        let tree = session.ui_tree().unwrap();
        assert_eq!(
            tree.get(1).unwrap().node(),
            UiNode::heading("= 777").unwrap()
        );
    }

    #[test]
    fn invalid_seed_like_calc_trigger_opens_clean_empty_session_without_history_errors() {
        for bad_seed in ["calc", "rechner", "Local Action", ""] {
            let mut session = CalcSession::<_, 4>::seeded(
                bad_seed,
                BudgetedEvaluator::new(ParsedEvaluator::new(), 64),
            );
            assert_eq!(session.expression(), "");
            assert_eq!(session.log().len(), 0);
            let tree = session.ui_tree().unwrap();
            assert_eq!(tree.get(0).unwrap().node(), UiNode::input("", 1).unwrap());
            assert_eq!(tree.get(1).unwrap().node(), UiNode::heading("= 0").unwrap());
        }
    }

    #[test]
    fn calc_inline_answer_decorator_computes_live_preview_and_skips_plain_triggers() {
        use badger_intent::{
            InlineAnswerLookup, IntentKind, IntentLookup, Intents, ResolvedAction,
        };

        let lookup = InlineAnswerLookup::new(
            Intents::new(),
            CalcInlineAnswer::new(BudgetedEvaluator::new(ParsedEvaluator::new(), 64)),
        );

        let expr = lookup.resolve("42 * 13");
        let top = expr.top().expect("inline answer");
        assert_eq!(top.label_text().as_str(), "= 546");
        assert!(matches!(
            top.action(),
            ResolvedAction::InlineAnswer(a)
                if a.intent() == IntentKind::CalculatorOpen && a.payload() == "42 * 13"
        ));

        let prefixed = lookup.resolve("calc 0xFF + 1");
        assert_eq!(prefixed.top().unwrap().label_text().as_str(), "= 256");
        assert!(matches!(
            prefixed.top().unwrap().action(),
            ResolvedAction::InlineAnswer(a) if a.payload() == "0xFF + 1"
        ));

        let trigger_only = lookup.resolve("calc");
        assert_eq!(
            trigger_only.top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::CalculatorOpen)
        );

        let bare_year = lookup.resolve("2026");
        assert!(!matches!(
            bare_year.top().unwrap().action(),
            ResolvedAction::InlineAnswer(_)
        ));
    }
}
