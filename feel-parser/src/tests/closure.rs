use super::*;
use crate::{AstNode, ClosureBuilder, parse_context, parse_expression, parse_unary_tests};
use rheon_feel::{FeelScope, scope};

#[test]
fn _0001() {
  let node = parse_context(&scope!(), r#" { x: 10, a: function(a) function(b) a * b + x } "#).unwrap();
  assert_eq!("[x]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0002() {
  let node = parse_context(&scope!(), r#" { x: 10, a: function(a) function(b) a * b + x } "#).unwrap();
  assert_eq!(r#"Closure({QualifiedName([Name("x")])})"#, format!("{:?}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0003() {
  let node = parse_expression(&scope!(), r#" 10 between 2 and 34 "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0004() {
  let node = parse_expression(&scope!(), r#" 1 + 2 "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0005() {
  let node = parse_expression(&scope!(), r#" 1 < 2"#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0006() {
  let node = parse_expression(&scope!(), r#" 1 <= 2"#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0007() {
  let node = parse_expression(&scope!(), r#" 1 > 2"#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0008() {
  let node = parse_expression(&scope!(), r#" 1 >= 2"#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0009() {
  let node = parse_expression(&scope!(), r#" @"2022-02-08" "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0010() {
  let node = parse_expression(&scope!(), r#" @"2022-02-08T10:11:12" "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0011() {
  let node = parse_expression(&scope!(), r#" @"P1D" "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0012() {
  let node = parse_expression(&scope!(), r#" @"P1Y" "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0013() {
  let node = parse_expression(&scope!(), r#" true and false "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0014() {
  let node = parse_expression(&scope!(), r#" [1..10] "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0015() {
  let node = AstNode::CommaList(vec![_num!(s!("1"), s!("2"))]);
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0016() {
  let node = AstNode::NegatedList(vec![_num!(s!("1"), s!("2"))]);
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0017() {
  let node = parse_expression(&scope!(), r#" "a" instance of function<string,string>->string "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0018() {
  let node = parse_expression(&scope!(), r#" ["a","b","c"] instance of list<string> "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0019() {
  let node = parse_expression(&scope!(), r#" [1..10] instance of range<number> "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0020() {
  let node = AstNode::Irrelevant;
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0021() {
  let node = AstNode::Out(b_num!(s!("1"), s!("2")), b_num!(s!("1"), s!("2")));
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0022() {
  let scope = FeelScope::default();
  let node = parse_context(&scope, r#" { a: { b: 1, c: "heute" } } "#).unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0023() {
  let node = parse_unary_tests(&scope!(), "<5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0024() {
  let node = parse_unary_tests(&scope!(), "<=5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0025() {
  let node = parse_unary_tests(&scope!(), ">5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0026() {
  let node = parse_unary_tests(&scope!(), "=>5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0027() {
  let node = parse_unary_tests(&scope!(), "=5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

#[test]
fn _0028() {
  let node = parse_unary_tests(&scope!(), "!=5").unwrap();
  assert_eq!("[]", format!("{}", ClosureBuilder::from_node(&node)));
}

/// A name that is read under a path whose base is no name is a name of the closure: the base
/// is an expression of its own, and the path is no name.
#[test]
fn a_name_under_a_path_with_another_base_is_closed_over() {
  let closure = |text: &str| format!("{}", ClosureBuilder::from_node(&parse_expression(&scope!(), text).unwrap()));
  assert_eq!("[x]", closure("function() x[1].v"));
  assert_eq!("[x]", closure("function() {r: x}.r"));
  assert_eq!("[string,x]", closure("function() string(x).length"));
  assert_eq!("[x,y]", closure("function() [x, y][1].a.b"));
  // a path of names is one name, as before
  assert_eq!("[x.v.w]", closure("function() x.v.w"));
  assert_eq!("[x.v,y]", closure("function() x.v + y"));
}
