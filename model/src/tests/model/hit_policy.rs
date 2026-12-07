//! Hit policy tests.

use crate::model::{BuiltinAggregator, HitPolicy};
use dsntk_common::Result;

#[test]
fn test_display() {
  assert_eq!("U", format!("{}", HitPolicy::Unique));
  assert_eq!("A", format!("{}", HitPolicy::Any));
  assert_eq!("P", format!("{}", HitPolicy::Priority));
  assert_eq!("F", format!("{}", HitPolicy::First));
  assert_eq!("C", format!("{}", HitPolicy::Collect(BuiltinAggregator::List)));
  assert_eq!("C#", format!("{}", HitPolicy::Collect(BuiltinAggregator::Count)));
  assert_eq!("C+", format!("{}", HitPolicy::Collect(BuiltinAggregator::Sum)));
  assert_eq!("C<", format!("{}", HitPolicy::Collect(BuiltinAggregator::Min)));
  assert_eq!("C>", format!("{}", HitPolicy::Collect(BuiltinAggregator::Max)));
  assert_eq!("O", format!("{}", HitPolicy::OutputOrder));
  assert_eq!("R", format!("{}", HitPolicy::RuleOrder));
}

#[test]
fn test_try_from() {
  assert!(HitPolicy::Unique == "U".try_into().unwrap());
  assert!(HitPolicy::Any == "A".try_into().unwrap());
  assert!(HitPolicy::Priority == "P".try_into().unwrap());
  assert!(HitPolicy::First == "F".try_into().unwrap());
  assert!(HitPolicy::Collect(BuiltinAggregator::List) == "C".try_into().unwrap());
  assert!(HitPolicy::Collect(BuiltinAggregator::Count) == "C#".try_into().unwrap());
  assert!(HitPolicy::Collect(BuiltinAggregator::Sum) == "C+".try_into().unwrap());
  assert!(HitPolicy::Collect(BuiltinAggregator::Min) == "C<".try_into().unwrap());
  assert!(HitPolicy::Collect(BuiltinAggregator::Max) == "C>".try_into().unwrap());
  assert!(HitPolicy::OutputOrder == "O".try_into().unwrap());
  assert!(HitPolicy::RuleOrder == "R".try_into().unwrap());
  let hit_policy: Result<HitPolicy> = "K".try_into();
  assert!(hit_policy.is_err());
}
