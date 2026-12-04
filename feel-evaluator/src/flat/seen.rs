//! What an evaluation ran: for the parts of an expression that an evaluation can leave out (a
//! branch of an `if`, the right operand of `and` and `or`, the body of a loop), whether it
//! evaluated them; and for the nodes that read an entry (a path, a qualified name, a name in the
//! predicate of a filter), whether a read found the entry null or not there. Noted while a
//! program compiled for it runs ([super::lower_seeing]). The evaluation itself is the one that
//! every other program has: a noting instruction changes no value.
//!
//! The functions that a host writes in the text of its context run in the evaluations of other
//! texts: the program of such a context ([super::lower_seeing] with `context`) notes its nodes
//! apart from those of the expression ([CONTEXT]).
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

/// The mark of a node of the text of the context in the number that an instruction notes: the
/// numbers of two texts are apart.
pub(crate) const CONTEXT: u32 = 1 << 31;

/// The notes of the nodes of the expression, and of the nodes of the text of the context.
type Notes = [Vec<u8>; 2];

thread_local! {
  static SEEN: RefCell<Option<Seen>> = const { RefCell::new(None) };
}

/// What an evaluation noted of the nodes of its expression, by their numbers: those of name
/// resolution; and of the nodes of the text of its context, by their numbers with a mark that
/// tells the two texts apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
  notes: Notes,
  /// Whether the evaluation ran a program of an expression that notes
  /// ([crate::prepare_seeing]). One that ran none noted nothing, and says of no part of the
  /// expression that it did not run.
  noting: bool,
}

impl Seen {
  /// Whether the evaluation evaluated the node `node`, one of those that a program compiled by
  /// [crate::prepare_seeing] notes.
  pub(crate) fn ran(&self, node: u32) -> bool {
    (!self.noting && place(node).0 == 0) || self.notes(node) & RAN != 0
  }

  /// What the reads of the node `node` found, of [NULL] and [MISSING]: over all its evaluations.
  pub(crate) fn found(&self, node: u32) -> u8 {
    self.notes(node) & (NULL | MISSING)
  }

  fn notes(&self, node: u32) -> u8 {
    let (text, at) = place(node);
    self.notes[text].get(at).copied().unwrap_or(0)
  }
}

/// That the text of a context was evaluated with notes in the functions written in it
/// ([crate::evaluate_seeing] gives it): what lets the reads of an evaluation leave out the parts
/// of those functions that noted nothing ([crate::ContextText::new]).
#[derive(Debug, Clone, Copy)]
pub struct Noted(pub(crate) ());

/// Runs `f`, an evaluation of a program compiled with [crate::prepare_seeing], and returns what
/// it gives with what the evaluation ran. An `f` that runs no such program gives notes that
/// leave nothing out. The notes of an evaluation around this one are put back when this one
/// ends, also when it panics.
pub fn seeing<T>(f: impl FnOnce() -> T) -> (T, Seen) {
  struct Restore(Option<Seen>);
  impl Drop for Restore {
    fn drop(&mut self) {
      SEEN.with(|seen| *seen.borrow_mut() = self.0.take());
    }
  }
  let mut restore = Restore(SEEN.with(|seen| seen.borrow_mut().replace(Seen::default())));
  let result = f();
  let seen = SEEN.with(|seen| std::mem::replace(&mut *seen.borrow_mut(), restore.0.take()));
  std::mem::forget(restore);
  (result, seen.unwrap_or_default())
}

/// A program of an expression that notes starts to run.
pub(crate) fn noting() {
  SEEN.with(|seen| {
    if let Some(seen) = seen.borrow_mut().as_mut() {
      seen.noting = true;
    }
  });
}

/// The text that the number `node` is of, and the number of the node in it.
fn place(node: u32) -> (usize, usize) {
  ((node >> 31) as usize, (node & !CONTEXT) as usize)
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
    if let Some(seen) = seen.borrow_mut().as_mut() {
      let (text, at) = place(node);
      let all = &mut seen.notes[text];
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
