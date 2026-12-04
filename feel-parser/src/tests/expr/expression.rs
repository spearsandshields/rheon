use super::super::*;

#[test]
fn _0002() {
  let scope = scope!();
  accept(
    &scope,
    StartExpression,
    r#"[12.45]"#,
    r#"
       List
       └─ Numeric
          └─ `12.45`
    "#,
    false,
  );
}
