//! What an evaluation ran: for the parts of an expression that an evaluation can leave out (a
//! branch of an `if`, the right operand of `and` and `or`, the body of a loop), whether it
//! evaluated them; and for the nodes that read an entry (a path, a qualified name, a name in the
//! predicate of a filter), whether a read found the entry null or not there. Noted while a
//! program compiled for it runs ([super::lower_seeing]). The evaluation itself is the one that
//! every other program has: a noting instruction changes no value.
//!
//! The notes are of the thread, as the diagnostics of an evaluation are: [seeing] starts them
//! around an evaluation and gives what it noted. Outside one, a noting instruction has no
//! effect.

use rheon_feel::Name;
use rheon_feel::values::Value;
use std::cell::RefCell;

/// The node was evaluated.
const RAN: u8 = 1;
/// A read of the node found its entry there, and null.
pub(crate) const NULL: u8 = 2;
/// A read of the node found no entry: its context has none of the name, or is none.
pub(crate) const MISSING: u8 = 4;

thread_local! {
  static SEEN: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// What an evaluation noted of the nodes of its expression, by their numbers: those of name
/// resolution ([super::Resolved::nodes]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
  notes: Vec<u8>,
}

impl Seen {
  /// Whether the evaluation evaluated the node `node`, one of those that a program compiled by
  /// [crate::prepare_seeing] notes.
  pub(crate) fn ran(&self, node: u32) -> bool {
    self.notes.get(node as usize).is_some_and(|notes| notes & RAN != 0)
  }

  /// What the reads of the node `node` found, of [NULL] and [MISSING]: over all its evaluations.
  pub(crate) fn found(&self, node: u32) -> u8 {
    self.notes.get(node as usize).map_or(0, |notes| notes & (NULL | MISSING))
  }
}

/// Runs `f`, an evaluation of a program compiled with [crate::prepare_seeing], and returns what
/// it gives with what the evaluation ran. The notes of an evaluation around this one are put
/// back when this one ends, also when it panics.
pub fn seeing<T>(f: impl FnOnce() -> T) -> (T, Seen) {
  struct Restore(Option<Vec<u8>>);
  impl Drop for Restore {
    fn drop(&mut self) {
      SEEN.with(|seen| *seen.borrow_mut() = self.0.take());
    }
  }
  let mut restore = Restore(SEEN.with(|seen| seen.borrow_mut().replace(vec![])));
  let result = f();
  let notes = SEEN.with(|seen| std::mem::replace(&mut *seen.borrow_mut(), restore.0.take()));
  std::mem::forget(restore);
  (result, Seen { notes: notes.unwrap_or_default() })
}

/// Notes that the node `node` was evaluated.
pub(crate) fn ran(node: u32) {
  note(node, RAN);
}

/// Whether an evaluation notes what it runs now.
pub(crate) fn active() -> bool {
  SEEN.with(|seen| seen.borrow().is_some())
}

/// Adds `notes` to those of the node `node`.
pub(crate) fn note(node: u32, notes: u8) {
  SEEN.with(|seen| {
    if let Some(all) = seen.borrow_mut().as_mut() {
      let at = node as usize;
      if all.len() <= at {
        all.resize(at + 1, 0);
      }
      all[at] |= notes;
    }
  });
}

/// What a read of the entry `name` of `base` finds, as FEEL reads `base.name`: of a context its
/// entry, of a list the entry of each item. Of a value that is no context nothing is noted: a
/// property of a value is no entry, and a null says nothing here (the read that found it null
/// says so, and the predicate of a filter is evaluated outside the filter first, where its
/// names are null).
pub(crate) fn entry_of(base: &Value, name: &Name) -> u8 {
  let of = |value: &Value| match value {
    Value::Context(context) => match context.get_entry(name) {
      Some(Value::Null(_)) => NULL,
      Some(_) => 0,
      None => MISSING,
    },
    _ => 0,
  };
  match base {
    Value::List(items) => items.iter().fold(0, |found, item| found | of(item)),
    other => of(other),
  }
}
