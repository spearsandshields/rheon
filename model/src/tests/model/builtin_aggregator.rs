//! BuiltinAggregator tests.

use crate::model::BuiltinAggregator;

#[test]
fn test_display() {
  assert_eq!("C", format!("{}", BuiltinAggregator::List));
  assert_eq!("C#", format!("{}", BuiltinAggregator::Count));
  assert_eq!("C+", format!("{}", BuiltinAggregator::Sum));
  assert_eq!("C<", format!("{}", BuiltinAggregator::Min));
  assert_eq!("C>", format!("{}", BuiltinAggregator::Max));
}
