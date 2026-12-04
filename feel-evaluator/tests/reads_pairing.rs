//! The reads of an evaluation leave a part out only when a note says that it did not run: with
//! notes that no noting program wrote, the answer is that of what the text can read.

use rheon_feel::FeelScope;
use rheon_feel::values::Value;
use rheon_feel_evaluator::{ContextText, Dialect, Given, Typing, evaluate, evaluate_seeing, path_text, prepare_seeing, prepare_with_dialect, seeing};
use rheon_feel_parser::{AstNode, parse_context, parse_expression};

fn scope_of(context: Value) -> FeelScope {
  let Value::Context(context) = context else {
    panic!("expected a context, found {context}");
  };
  FeelScope::from(std::sync::Arc::unwrap_or_clone(context))
}

fn read(scope: &FeelScope, given: Given<'_>, node: &AstNode, noting: bool) -> Vec<String> {
  let evaluator = if noting {
    prepare_seeing(node, Dialect::Feel)
  } else {
    prepare_with_dialect(node, Dialect::Feel)
  };
  let (_, seen) = seeing(|| evaluator(scope));
  let mut typing = Typing::new(scope);
  typing.given(given);
  typing.reads_seen(node, &seen).paths.iter().map(|path| path_text(&path.segments)).collect()
}

#[test]
fn a_program_that_notes_nothing_leaves_no_branch_out() {
  let empty = FeelScope::default();
  let context = parse_context(&empty, "{a: true, b: 1, c: 2}").unwrap();
  let scope = scope_of(evaluate(&empty, &context).into_result().unwrap());
  let node = parse_expression(&scope, "if a then b else c").unwrap();
  assert_eq!(read(&scope, Given::Data, &node, true), ["a", "b"]);
  assert_eq!(read(&scope, Given::Data, &node, false), ["a", "b", "c"]);
}

#[test]
fn a_context_that_notes_nothing_leaves_no_branch_of_its_functions_out() {
  let empty = FeelScope::default();
  let text = "{t: true, x: 1, y: 2, f: function() if t then x else y}";
  let context = parse_context(&empty, text).unwrap();

  let (outcome, noted) = evaluate_seeing(&empty, &context);
  let scope = scope_of(outcome.into_result().unwrap());
  let node = parse_expression(&scope, "f()").unwrap();
  let paired = ContextText::new(&context, Some(noted));
  assert_eq!(read(&scope, Given::Text(&paired), &node, true), ["f", "t", "x"]);

  let scope = scope_of(evaluate(&empty, &context).into_result().unwrap());
  let node = parse_expression(&scope, "f()").unwrap();
  let unpaired = ContextText::new(&context, None);
  assert_eq!(read(&scope, Given::Text(&unpaired), &node, true), ["f", "t", "x", "y"]);
}
