//! What an expression reads of the values of its scope, without evaluating it: for each name of
//! the scope, the parts of its value that the expression can read.
//!
//! The answer is **exact or wider, never narrower**: an evaluation with a scope that holds only
//! what the answer lists gives what the evaluation with the whole scope gives. So the walk is
//! over every node of the tree as name resolution leaves it ([crate::flat::resolve]), and it
//! reads the value of every operand **whole** unless the construct is one of the few that are
//! known to pass a value on without looking into it:
//!
//! - a path (`a.b`) reads the entry of what its base is, a filter the items of its list, a
//!   loop the items of its domains;
//! - an entry of a context literal, a branch of `if`, an item of a list literal and the body of
//!   a `for` are what the construct gives, read only as far as that is read;
//! - an argument of a function definition of the text is what its parameter is in the body;
//! - a few built-in functions give back their argument or its items without comparing them
//!   ([PASSING]), and `get value` with a key that is a string literal is a path.
//!
//! Everything else (an operator, a comparison, an argument of another function, the result of
//! the expression) reads a value whole: all of it, however deep it is.
//!
//! A value is followed as a **source**: the paths of the scope it can be (a set), or for a
//! context literal the sources of its entries. A source is *lifted* once for each list it was
//! put in, so that `for x in l return x.a` is the list of `l[].a`, and an item of it is `l[].a`
//! again. Whether a path is a list is read from the value of the scope or from the type that
//! the host states for it; where neither says, an entry of a path is written as an entry
//! (`loans.amount`), also when the value turns out to be a list of contexts.
//!
//! **A function that the scope holds** reads the names of the context it was written in, and
//! its body is not in the text. When the scope was given as the text of a context literal
//! ([Given::Text]), a function that an entry of that literal is (or an entry of a context literal
//! that an entry is) is followed like a function definition of the text: its body is walked
//! where it is invoked, and a name that its body reads of those literals is the path of that
//! entry in the scope. A function that the scope holds anywhere else (an item of a list, an
//! entry that copies another, one that an expression gave) is not followed: an expression that
//! reads a value with such a function in it reads every name of the scope whole. The values
//! at a path are looked through for functions when the path is read whole, not before: the
//! cost of a walk grows with what the text reads, not with the scope. The text of the context
//! is read once for all the walks of a request ([ContextText]).
//!
//! **A function that is read as a value** (returned, put in a list, passed on) holds what it
//! closed over, and what reads the value can read that: the names that the evaluator keeps
//! with a function ([ClosureBuilder], one list for the evaluator and for this walk) are read
//! whole.
//!
//! **What one evaluation read** ([Typing::reads_seen]) is the same walk without the parts that
//! the evaluation did not evaluate ([crate::Seen]): a branch of an `if`, the right operand of
//! `and` and `or`, the body of a loop. Such a part gave no value, so the evaluation is that of
//! the text with `null` in its place, and the walk of that text is what the evaluation read:
//! never narrower, by the same rule. Every other part is walked as if it was evaluated. A part
//! is left out only when a note can say that it did not run: notes that no noting program
//! wrote leave nothing out, of the expression ([crate::Seen]) and of the functions of a context
//! that was not evaluated to note ([ContextText::new]).

use super::types::{ANY, Kind};
use super::{Given, TypeId, Typing};
use crate::flat::seen::{CONTEXT, MISSING, NULL, Noted, Seen};
use crate::flat::{Info, LayoutKind, NONE, Place, Read, Region, RegionKind, Resolved, Target, resolve_names, variables};
use rheon_feel::Name;
use rheon_feel::signatures::built_in;
use rheon_feel::values::Value;
use rheon_feel_parser::{AstNode, ClosureBuilder};
use std::collections::HashMap;

/// The most nodes that one analysis walks: the body of a function definition is walked again
/// at each invocation, with the sources of the arguments. Beyond it the answer is not complete.
const MAX_STEPS: usize = 200_000;

/// The deepest that the walk goes: the depth of the tree and of the invocations in each other.
const MAX_DEPTH: usize = 300;

/// The most sources that one value can be before it is read whole.
const MAX_UNION: usize = 32;

/// The most values of the scope that are looked at to say whether the items of a list have an
/// entry: beyond it, they may have it.
const MAX_ITEMS: usize = 20_000;

/// The most values of the scope that are looked at to say whether a path has a null or a value
/// that is not there: beyond it, it may have both.
const MAX_HOLES: usize = 200_000;

/// The most places that are kept for one path.
const MAX_PLACES: usize = 64;

/// The built-in functions that give back their first argument, or a list of its items and of
/// the other arguments, without comparing the items: with positional arguments.
const PASSING: [&str; 6] = ["reverse", "sublist", "remove", "append", "concatenate", "insert before"];

/// A segment of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
  /// The entry of this name: of the scope for the first segment, of a context for the others.
  Entry(Name),
  /// The items of a list.
  Items,
}

/// A part of a value of the scope that an expression reads.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPath {
  pub segments: Vec<Segment>,
  /// Whether the value at the path is read as a value: all of it can be read. Otherwise only
  /// what the paths below it read, and that it is there.
  pub whole: bool,
  /// Where the text reads it, as byte ranges, in the order of the text.
  pub places: Vec<(usize, usize)>,
  /// Those of `places` where the value of the text is the value at the path itself (a name of
  /// the scope, a path of names), not a list of such values or one value of several.
  pub exact: Vec<(usize, usize)>,
  /// The type of the value at the path when it is known for certain: the type of the value
  /// that the scope holds, or the type that an outline states. `Any` for the items of a list of
  /// the scope (they have the type of the first item), and where no type is known.
  pub feel_type: rheon_feel::FeelType,
  /// Of what one evaluation read ([Typing::reads_seen]): a read of the path found its entry
  /// there, and null (a name of the scope that is null).
  pub null: bool,
  /// Of what one evaluation read: a read of the path found no entry (its context has none of
  /// the name, or is no context), or nothing gives the name.
  pub missing: bool,
}

/// What an expression reads ([Typing::reads]).
#[derive(Debug, Clone, PartialEq)]
pub struct Reads {
  pub paths: Vec<ReadPath>,
  /// The names that the text reads and that nothing gives: no construct of the text binds
  /// them, the scope has no value of them and they are no built-in functions. Only asked for.
  pub unknown: Vec<(Name, Vec<(usize, usize)>)>,
  /// The entries that the text reads of a context that is known to have no such entry: a
  /// context of the scope (whose entries the scope or an outline says) or one that the text
  /// makes. Each with the path of the context as text (empty for a context of the text), the
  /// name, and the places of the paths that read it.
  pub missing: Vec<MissingEntry>,
  /// Whether the walk ended: when it did not (`MAX_STEPS`, `MAX_DEPTH`), the expression can
  /// read more than `paths` lists.
  pub complete: bool,
}

/// An entry that a context is known not to have ([Reads::missing]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingEntry {
  /// The path of the context in the scope, as text; empty for a context that the text makes.
  pub of: String,
  pub name: Name,
  pub places: Vec<(usize, usize)>,
}

/// What the walk knows of a value: its source, and the function definition it is.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Val {
  /// An index of [Walk::sources], [NONE] for a value that is made of no value of the scope.
  source: u32,
  /// The lists that the source was put in.
  lift: u8,
  /// An index of [Walk::defs], [NONE] when the value is no function definition of the text.
  def: u32,
}

impl Val {
  const NONE: Val = Val { source: NONE, lift: 0, def: NONE };
  /// What the binder of an entry of a context literal holds before the entry has its value:
  /// a function written in the literal does not read the entry then, but the name further out.
  const UNSET: Val = Val {
    source: NONE,
    lift: u8::MAX,
    def: NONE,
  };
}

enum Source {
  /// The value at a path ([Walk::paths]).
  Path(u32),
  /// A context made by the text: its entries.
  Record(Vec<(Name, Val)>),
  /// One of several values.
  Union(Vec<Val>),
}

struct PathNode {
  parent: u32,
  /// The name of the entry, None for the items of a list.
  segment: Option<Name>,
  ty: TypeId,
  whole: bool,
  places: Vec<(u32, u32)>,
  /// Those of `places` where the value of the text is the value at the path itself.
  exact: Vec<(u32, u32)>,
  /// What the reads of an evaluation found there ([NULL], [MISSING]).
  found: u8,
  /// The source that is this path.
  source: u32,
  /// The function written in the text of the context that the value at the path is: an index
  /// of [Walk::defs], [NONE] for any other value.
  def: u32,
  has_children: bool,
  /// Whether the path is of the items of a list, or below them: the type of the items of a
  /// list of the scope is that of its first item, and another item can have other entries.
  in_list: bool,
}

/// A function definition of the text, or of the text of the context.
struct Def {
  node: u32,
  /// The text it is of: 0 for the expression, [CONTEXT] for the text of the context.
  mark: u32,
  /// The frame it was reached in.
  frame: u32,
  /// Whether it left the place where the walk can follow it (it was read whole): its body was
  /// walked with parameters of no source, and an invocation of it reads its arguments whole.
  escaped: bool,
  /// Whether its body invoked it while it was walked: what that invocation gives is not
  /// followed, so what the walk of the body gives is read whole.
  recursive: bool,
  /// The binders around it as they were when their constructs ended, by their slots: a slot
  /// is used again by a construct after its own, and the function reads what was there.
  kept: HashMap<u32, Val>,
  /// The same for the items of the filters it is written in, by their records.
  kept_items: HashMap<u32, Val>,
}

/// What a name that a body reads from outside is when nothing outside has it.
#[derive(Clone, Copy, PartialEq)]
enum Absent {
  /// A name that nothing gives: an unknown name, or a name of the scope to give.
  Unknown,
  /// No unknown name: an item of a filter can give it.
  Optional,
  /// Not read at all: of the names that a function closes over ([Walk::closed]), which are
  /// kept with the function only when something outside has them. The list of those names
  /// has the parameters and the variables of the body among them.
  NotRead,
}

impl Absent {
  fn of(optional: bool) -> Self {
    if optional { Absent::Optional } else { Absent::Unknown }
  }
}

#[derive(Clone, Copy)]
enum Outer {
  /// The names of the scope.
  Root,
  /// The text of the context: it was evaluated with no names around it.
  Context,
  /// Where a function definition is written: the frame and the region, and the definition
  /// (an index of [Walk::defs]).
  Site { frame: u32, region: u32, def: u32 },
}

struct Frame {
  base: u32,
  outer: Outer,
  /// The items of the filters whose predicates are being walked, by their records.
  items: Vec<Val>,
}

/// Whether a value has an entry of a name.
enum Has {
  Yes,
  No,
  Maybe,
}

struct Walk<'a, 's, 'n> {
  typing: &'a mut Typing<'s>,
  /// The text that is walked now: the expression, or the text of the context for the body of a
  /// function written there.
  unit: &'a Resolved<'n>,
  /// The mark of that text in the numbers of [Seen] and of [Walk::active].
  mark: u32,
  expression: &'a Resolved<'n>,
  /// The text of the context, when the scope was given as one.
  context: Option<&'a ContextText<'n>>,
  /// The functions that the text of the context writes where the scope holds them, as far as
  /// the walk came to their paths: by the names of the path, the definition (an index of
  /// [Walk::defs]), or [NONE] where the scope holds no function.
  placed: HashMap<Vec<Name>, u32>,
  place: &'a dyn Fn(&AstNode) -> Option<(usize, usize)>,
  /// Whether a name that nothing gives is reported, and is no path.
  known: bool,
  /// What an evaluation ran, for the reads of that evaluation; None for what the text can read.
  seen: Option<&'a Seen>,
  frames: Vec<Frame>,
  slots: Vec<Val>,
  sources: Vec<Source>,
  paths: Vec<PathNode>,
  interned: HashMap<(u32, Option<Name>), u32>,
  defs: Vec<Def>,
  active: Vec<u32>,
  unknown: Vec<(Name, Vec<(usize, usize)>)>,
  missing: Vec<MissingEntry>,
  /// The names of the scope read so far, each with the key that the scope writes it as.
  roots: HashMap<Name, Name>,
  /// Whether the items of a list of the scope at a path have an entry of a name: all, none, or
  /// (None) some ([Walk::items_have]).
  items: HashMap<(u32, Name), Option<bool>>,
  /// Whether the name read last is a built-in function: no value of the scope and no binder.
  built_in: bool,
  /// The `for` expressions whose results so far were read: the frame and the record of each.
  partials: Vec<(u32, u32)>,
  /// Whether a function that the scope holds was read and is not followed: its body is not in
  /// a text that says where it was written, and it reads the names of the context it was
  /// written in.
  everything: bool,
  depth: usize,
  steps: usize,
  complete: bool,
}

/// The text of a context literal that gave a scope its values ([Given::Text]), read once for
/// every expression whose reads follow the functions written in it.
pub struct ContextText<'s> {
  unit: Resolved<'s>,
  /// The context literals of the text whose entries are entries of the scope, by their
  /// layouts: each with the path of its context in the scope (none for the text itself).
  spine: HashMap<u32, Vec<Name>>,
  /// The functions that entries of those literals are, by the names of their paths: their
  /// nodes.
  functions: HashMap<Vec<Name>, u32>,
  /// Whether the text writes a function anywhere: the values of a text that writes none hold
  /// none, and are not looked through for one.
  writes_functions: bool,
  /// Whether the functions written in the text note what they run.
  noted: bool,
}

impl<'s> ContextText<'s> {
  /// Reads `text`, the tree of the context literal. `noted` is what
  /// [evaluate_seeing](crate::evaluate_seeing) gave when it evaluated this `text` into the
  /// values of the scope: the functions written in the text then note what they run, and the
  /// reads of an evaluation ([Typing::reads_seen]) leave out the parts of their bodies that
  /// the evaluation did not evaluate. Without it, every part of a body that an evaluation
  /// invoked counts as evaluated.
  pub fn new(text: &'s AstNode, noted: Option<Noted>) -> Self {
    let unit = resolve_names(text);
    let mut spine = HashMap::new();
    let mut functions = HashMap::new();
    spine_of(&unit, unit.root(), &mut vec![], &mut spine, &mut functions);
    let writes_functions = unit.nodes.iter().any(|node| matches!(node.ast, AstNode::FunctionDefinition(..)));
    Self {
      unit,
      spine,
      functions,
      writes_functions,
      noted: noted.is_some(),
    }
  }
}

impl std::fmt::Debug for ContextText<'_> {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("ContextText").field("functions", &self.functions.len()).field("noted", &self.noted).finish()
  }
}

/// The context literal `id` of the text of a context, whose value the scope holds at the path
/// `prefix`: its layout (into `spine`), the functions that its entries are (into `functions`,
/// by their paths), and the context literals that its entries are.
fn spine_of(unit: &Resolved<'_>, id: u32, prefix: &mut Vec<Name>, spine: &mut HashMap<u32, Vec<Name>>, functions: &mut HashMap<Vec<Name>, u32>) {
  let node = &unit.nodes[id as usize];
  let (AstNode::Context(_), Info::Context { layout, .. }) = (node.ast, &node.info) else {
    return;
  };
  if prefix.len() >= MAX_DEPTH {
    return;
  }
  spine.insert(*layout, prefix.clone());
  for &entry in unit.kids(id) {
    let (AstNode::ContextEntry(key, _), &[_, value]) = (unit.nodes[entry as usize].ast, unit.kids(entry)) else {
      continue;
    };
    let AstNode::ContextEntryKey(name) = key.as_ref() else {
      continue;
    };
    prefix.push(name.clone());
    let entry = &unit.nodes[value as usize];
    match (entry.ast, &entry.info) {
      (AstNode::FunctionDefinition(_, body), Info::Function { proto }) if *proto != NONE && matches!(body.as_ref(), AstNode::FunctionBody(_, false)) => {
        functions.insert(prefix.clone(), value);
      }
      (AstNode::Context(_), _) => spine_of(unit, value, prefix, spine, functions),
      _ => {}
    }
    prefix.pop();
  }
}

impl Typing<'_> {
  /// What the expression `node` reads of the scope. `place` gives the place of a node of the
  /// tree in the text (see `rheon_feel_parser::Positioned`). With `known`, a name that nothing
  /// gives is listed as unknown; without, it is a path, a name that the host is to give. With
  /// `unary_tests` the tested value, the name `?`, is read whole.
  pub fn reads(&mut self, node: &AstNode, place: &dyn Fn(&AstNode) -> Option<(usize, usize)>, known: bool, unary_tests: bool) -> Reads {
    self.reads_with(node, place, known, unary_tests, None)
  }

  /// What one evaluation of the expression `node` read of the scope: [Typing::reads] without the
  /// parts that the evaluation did not evaluate. `seen` is what an evaluation of the evaluator
  /// that [prepare_seeing](crate::prepare_seeing) built of the same `node` noted, in the scope
  /// that this typing is of. A name that nothing gives is a path, read whole: the evaluation
  /// read it and found nothing. The paths are in the order of their texts.
  pub fn reads_seen(&mut self, node: &AstNode, seen: &Seen) -> Reads {
    let mut reads = self.reads_with(node, &|_| None, true, false, Some(seen));
    for (name, _) in reads.unknown.drain(..) {
      reads.paths.push(ReadPath {
        segments: vec![Segment::Entry(name)],
        whole: true,
        places: vec![],
        exact: vec![],
        feel_type: rheon_feel::FeelType::Any,
        null: false,
        missing: true,
      });
    }
    reads.paths.sort_by_cached_key(|path| text(&path.segments));
    reads
  }

  fn reads_with(&mut self, node: &AstNode, place: &dyn Fn(&AstNode) -> Option<(usize, usize)>, known: bool, unary_tests: bool, seen: Option<&Seen>) -> Reads {
    let unit = resolve_names(node);
    let context = match self.given {
      Given::Text(text) if !self.outlined() => Some(text),
      _ => None,
    };
    let mut walk = Walk {
      typing: self,
      unit: &unit,
      mark: 0,
      expression: &unit,
      context,
      placed: HashMap::new(),
      place,
      known,
      seen,
      frames: vec![],
      slots: vec![],
      sources: vec![],
      paths: vec![],
      interned: HashMap::new(),
      defs: vec![],
      active: vec![],
      unknown: vec![],
      missing: vec![],
      roots: HashMap::new(),
      items: HashMap::new(),
      built_in: false,
      partials: vec![],
      everything: false,
      depth: 0,
      steps: 0,
      complete: true,
    };
    // the frame of the text of the context is the first: the functions written there are of it
    walk.enter(0, Outer::Context);
    if unary_tests {
      let tested = walk.root(&Name::from("?"), None);
      walk.whole(tested);
    }
    let frame = walk.enter(unit.root.binders, Outer::Root);
    let result = walk.flow(frame, unit.root());
    walk.whole(result);
    walk.finish()
  }
}

impl<'a, 'n> Walk<'a, '_, 'n> {
  fn enter(&mut self, binders: u32, outer: Outer) -> usize {
    let base = self.slots.len();
    self.slots.resize(base + binders as usize, Val::NONE);
    self.frames.push(Frame {
      base: base as u32,
      outer,
      items: vec![],
    });
    self.frames.len() - 1
  }

  fn leave(&mut self) {
    if let Some(frame) = self.frames.pop() {
      self.slots.truncate(frame.base as usize);
    }
  }

  fn slot(&mut self, frame: usize, slot: u32) -> Option<&mut Val> {
    let base = self.frames.get(frame)?.base as usize;
    let end = self.frames.get(frame + 1).map_or(self.slots.len(), |next| next.base as usize);
    self.slots.get_mut(base..end)?.get_mut(slot as usize)
  }

  fn set(&mut self, frame: usize, place: Place, val: Val) {
    if let Place::Slot(slot) = place
      && let Some(held) = self.slot(frame, slot)
    {
      *held = val;
    }
  }

  //----------------------------------------------------------------------------------------------
  // Sources
  //----------------------------------------------------------------------------------------------

  fn source(&mut self, source: Source) -> u32 {
    self.sources.push(source);
    self.sources.len() as u32 - 1
  }

  /// The path `segment` below `parent` ([NONE] for a name of the scope), of the type `ty`.
  fn intern(&mut self, parent: u32, segment: Option<Name>, ty: TypeId) -> u32 {
    if let Some(&path) = self.interned.get(&(parent, segment.clone())) {
      return path;
    }
    let path = self.paths.len() as u32;
    let source = self.source(Source::Path(path));
    let in_list = segment.is_none() || self.paths.get(parent as usize).is_some_and(|parent| parent.in_list);
    let def = match &segment {
      Some(name) if !in_list && self.context.is_some_and(|text| !text.functions.is_empty()) => {
        let mut names = self.names_of(parent);
        names.push(name.clone());
        self.placed_def(names)
      }
      _ => NONE,
    };
    self.paths.push(PathNode {
      parent,
      segment: segment.clone(),
      ty,
      whole: false,
      places: vec![],
      exact: vec![],
      found: 0,
      source,
      def,
      has_children: false,
      in_list,
    });
    if let Some(parent) = self.paths.get_mut(parent as usize) {
      parent.has_children = true;
    }
    self.interned.insert((parent, segment), path);
    path
  }

  /// The value at `path`, in `lift` lists: the function that the text of the context writes
  /// there when it is the value itself.
  fn of_path(&self, path: u32, lift: u8) -> Val {
    let node = &self.paths[path as usize];
    Val {
      source: node.source,
      lift,
      def: if lift == 0 { node.def } else { NONE },
    }
  }

  /// The names of the path `path` from the name of the scope down; of a path through the
  /// items of a list, the names without them.
  fn names_of(&self, path: u32) -> Vec<Name> {
    let mut names = vec![];
    let mut at = self.paths.get(path as usize);
    while let Some(node) = at {
      names.extend(node.segment.clone());
      at = self.paths.get(node.parent as usize);
    }
    names.reverse();
    names
  }

  /// The segments of the path `path` from the name of the scope down.
  fn segments_of(&self, path: u32) -> Vec<Segment> {
    let mut segments = vec![];
    let mut at = self.paths.get(path as usize);
    while let Some(node) = at {
      segments.push(match &node.segment {
        Some(name) => Segment::Entry(name.clone()),
        None => Segment::Items,
      });
      at = self.paths.get(node.parent as usize);
    }
    segments.reverse();
    segments
  }

  /// The definition of the function that the text of the context writes at the path of the
  /// names `names`, when the scope holds a function there; [NONE] otherwise.
  fn placed_def(&mut self, names: Vec<Name>) -> u32 {
    if let Some(&def) = self.placed.get(&names) {
      return def;
    }
    let written = self.context.and_then(|text| text.functions.get(&names).copied());
    let def = match written {
      Some(node) if matches!(self.value_at(&names), Some(Value::FunctionDefinition(_))) => {
        self.defs.push(Def {
          node,
          mark: CONTEXT,
          frame: 0,
          escaped: false,
          recursive: false,
          kept: HashMap::new(),
          kept_items: HashMap::new(),
        });
        self.defs.len() as u32 - 1
      }
      _ => NONE,
    };
    self.placed.insert(names, def);
    def
  }

  /// The value that the scope holds at the path of the names `names`: each name but the last
  /// names a context.
  fn value_at(&self, names: &[Name]) -> Option<Value> {
    let (root, rest) = names.split_first()?;
    let mut value = self.typing.scope.get_value(root)?;
    for name in rest {
      value = match value {
        Value::Context(context) => context.get_entry(name).cloned()?,
        _ => return None,
      };
    }
    Some(value)
  }

  /// The value at the path `path` is read whole: a function in it can be invoked by what reads
  /// it. One that the text of the context writes there leaves the walk ([Walk::escape]); any
  /// other reads names that are not known. The values at the path are looked through for
  /// functions here, when they are read whole and not before: not those of a scope of data or
  /// of a text that writes no function, nor of one whose types an outline states (no value
  /// says more than the outline).
  fn functions_of(&mut self, path: u32) {
    if self.typing.outlined() || matches!(self.typing.given, Given::Data) || self.context.is_some_and(|text| !text.writes_functions) {
      return;
    }
    let segments = self.segments_of(path);
    let Some((Segment::Entry(root), rest)) = segments.split_first() else {
      return;
    };
    let Some(value) = self.typing.scope.get_value(root) else {
      return;
    };
    let mut found: Vec<Vec<Segment>> = vec![];
    functions_at(&value, rest, &mut vec![Some(root)], &mut found);
    for at in found {
      let names: Option<Vec<Name>> = at
        .iter()
        .map(|segment| match segment {
          Segment::Entry(name) => Some(name.clone()),
          Segment::Items => None,
        })
        .collect();
      match names.map_or(NONE, |names| self.placed_def(names)) {
        NONE => self.everything = true,
        def => self.escape(def),
      }
    }
  }

  /// The entry `name` of the context literal of the text of the context whose value the scope
  /// holds at the path `prefix`, read by the body of a function written in that text.
  fn placed_entry(&mut self, prefix: &[Name], name: &Name) -> Val {
    let Some((first, rest)) = prefix.split_first() else {
      return self.root(name, None);
    };
    let mut val = self.root(first, None);
    for segment in rest {
      val = self.entry(val, segment);
    }
    let entry = self.entry(val, name);
    // of an evaluation: the entry has one value for all of it
    if self.seen.is_some()
      && let Some(Source::Path(path)) = self.sources.get(entry.source as usize)
    {
      let path = *path;
      let names = self.names_of(path);
      if matches!(self.value_at(&names), Some(Value::Null(_))) {
        self.paths[path as usize].found |= NULL;
      }
    }
    entry
  }

  /// The place in the text of the node `ast`: of the expression only.
  fn at(&self, ast: &AstNode) -> Option<(usize, usize)> {
    if self.mark == 0 { (self.place)(ast) } else { None }
  }

  /// The name `name` of the scope, read at `at`.
  fn root(&mut self, name: &Name, at: Option<(usize, usize)>) -> Val {
    let ty = self.typing.value(name).unwrap_or(ANY);
    // the segment is the key as the scope writes it
    let key = match self.roots.get(name) {
      Some(key) => key.clone(),
      None => {
        let key = self.typing.written_key(name);
        self.roots.insert(name.clone(), key.clone());
        key
      }
    };
    let path = self.intern(NONE, Some(key), ty);
    self.note(path, at, true);
    // of an evaluation: the name has one value for all of it
    if self.seen.is_some() {
      self.paths[path as usize].found |= match self.typing.scope.get_value(name) {
        Some(Value::Null(_)) => NULL,
        Some(_) => 0,
        None => MISSING,
      };
    }
    self.of_path(path, 0)
  }

  /// Whether `val` is a value of the scope and nothing else: a path, or one of several paths.
  /// An entry of a context that the text makes is no entry of the scope, whatever its value is.
  fn of_scope(&self, val: Val) -> bool {
    match self.sources.get(val.source as usize) {
      Some(Source::Path(_)) => true,
      Some(Source::Union(members)) => members.iter().all(|member| matches!(self.sources.get(member.source as usize), Some(Source::Path(_)))),
      _ => false,
    }
  }

  /// Of an evaluation: what the reads of the node `id` found, in `base`, a value of the scope
  /// ([Walk::of_scope]), is what was found at the paths that `val`, the value of the node, is.
  fn found(&mut self, id: u32, base: Val, val: Val) {
    let found = self.seen.map_or(0, |seen| seen.found(id | self.mark));
    if found == 0 || val.source == NONE || !self.of_scope(base) {
      return;
    }
    let paths: Vec<u32> = match &self.sources[val.source as usize] {
      Source::Path(path) => vec![*path],
      Source::Union(members) => members
        .iter()
        .filter_map(|member| match self.sources.get(member.source as usize) {
          Some(Source::Path(path)) => Some(*path),
          _ => None,
        })
        .collect(),
      Source::Record(_) => vec![],
    };
    for path in paths {
      self.paths[path as usize].found |= found;
    }
  }

  fn note(&mut self, path: u32, at: Option<(usize, usize)>, exact: bool) {
    if let Some((start, end)) = at {
      let node = &mut self.paths[path as usize];
      let place = (start as u32, end as u32);
      if node.places.len() < MAX_PLACES && !node.places.contains(&place) {
        node.places.push(place);
      }
      if exact && node.exact.len() < MAX_PLACES && !node.exact.contains(&place) {
        node.exact.push(place);
      }
    }
  }

  /// Notes the place `at` for the paths that `val` is.
  fn note_val(&mut self, val: Val, at: Option<(usize, usize)>) {
    if at.is_none() || val.source == NONE {
      return;
    }
    match &self.sources[val.source as usize] {
      Source::Path(path) => self.note(*path, at, val.lift == 0),
      Source::Union(members) => {
        let paths: Vec<u32> = members
          .iter()
          .filter_map(|member| match self.sources.get(member.source as usize) {
            Some(Source::Path(path)) => Some(*path),
            _ => None,
          })
          .collect();
        for path in paths {
          self.note(path, at, false);
        }
      }
      Source::Record(_) => {}
    }
  }

  /// Reads `val` whole: every path it can be, the entries of a context it is, and a function
  /// definition it is leaves the walk ([Walk::escape]).
  fn whole(&mut self, val: Val) {
    let mut stack = vec![val];
    while let Some(val) = stack.pop() {
      if val.def != NONE {
        self.escape(val.def);
      }
      if val.source == NONE {
        continue;
      }
      let path = match &self.sources[val.source as usize] {
        Source::Path(path) => *path,
        Source::Record(entries) => {
          stack.extend(entries.iter().map(|(_, entry)| *entry));
          continue;
        }
        Source::Union(members) => {
          stack.extend(members.iter().copied());
          continue;
        }
      };
      if !std::mem::replace(&mut self.paths[path as usize].whole, true) {
        self.functions_of(path);
      }
    }
  }

  /// A function definition that the walk can not follow further. The value of the function
  /// holds what it closed over, the names that every part of its body reads from where it is
  /// written, and what reads the value can read them (the text of a function shows them): they
  /// are read whole ([Walk::closed]). Its body is walked with parameters of no source, for
  /// what an invocation of it reads.
  fn escape(&mut self, def: u32) {
    let Def { node, frame, escaped, .. } = self.defs[def as usize];
    if escaped {
      return;
    }
    self.defs[def as usize].escaped = true;
    self.closed(def);
    if self.active.contains(&(node | self.defs[def as usize].mark)) {
      // its body is being walked: what that walk gives is read whole when it ends
      self.defs[def as usize].recursive = true;
      return;
    }
    if let Some(result) = self.call(def, node, frame, &[], None) {
      self.whole(result);
    }
  }

  /// Reads whole what the function `def` closes over: the names that the evaluator keeps with
  /// the value of the function ([ClosureBuilder] lists them, for the evaluator and for this
  /// walk), each read from where the function is written. Of a path of names the value at the
  /// path when each of its entries is known to be there, and the value of the first name
  /// otherwise: that is what the evaluator keeps.
  fn closed(&mut self, def: u32) {
    let Def { node, mark, frame, .. } = self.defs[def as usize];
    let built_in = self.built_in;
    self.in_text(mark, |walk| {
      let unit = walk.unit;
      let written = &unit.nodes[node as usize];
      let AstNode::FunctionDefinition(parameters, body) = written.ast else {
        return;
      };
      let outer = Outer::Site {
        frame,
        region: written.region,
        def,
      };
      let body_frame = walk.enter(0, outer);
      for name in ClosureBuilder::from_function_definition(parameters, body).iter() {
        let Some((first, rest)) = name.split_first() else {
          continue;
        };
        let Some(index) = unit.names.iter().position(|known| **known == *first) else {
          continue;
        };
        let head = walk.outside(body_frame, index as u32, None, Absent::NotRead);
        let (mut val, mut through) = (head, true);
        for entry in rest {
          through = through && matches!(walk.has(val, entry), Has::Yes);
          val = walk.entry(val, entry);
        }
        walk.whole(if through { val } else { head });
      }
      walk.leave();
    });
    self.built_in = built_in;
  }

  /// Runs `f` with the text of the mark `mark` as the text that is walked.
  fn in_text<T>(&mut self, mark: u32, f: impl FnOnce(&mut Self) -> T) -> T {
    let back = (self.unit, self.mark);
    self.unit = match self.context {
      Some(context) if mark != 0 => &context.unit,
      _ => self.expression,
    };
    self.mark = mark;
    let result = f(self);
    (self.unit, self.mark) = back;
    result
  }

  /// The function definitions in `val` that were reached in the frame `leaving` or after it
  /// leave the walk: their frames end.
  fn settle(&mut self, val: Val, leaving: usize) {
    let mut stack = vec![val];
    let mut seen = 0usize;
    while let Some(val) = stack.pop() {
      seen += 1;
      if seen > MAX_STEPS {
        self.complete = false;
        return;
      }
      if val.def != NONE && self.defs[val.def as usize].frame as usize >= leaving {
        self.escape(val.def);
      }
      if val.source == NONE {
        continue;
      }
      match &self.sources[val.source as usize] {
        Source::Path(_) => {}
        Source::Record(entries) => stack.extend(entries.iter().map(|(_, entry)| *entry)),
        Source::Union(members) => stack.extend(members.iter().copied()),
      }
    }
  }

  /// The value without the function definition it is, which leaves the walk.
  fn plain(&mut self, val: Val) -> Val {
    if val.def != NONE {
      self.escape(val.def);
    }
    Val { def: NONE, ..val }
  }

  /// One of the values `a` and `b`.
  fn union(&mut self, a: Val, b: Val) -> Val {
    let (a, b) = (self.plain(a), self.plain(b));
    if a == b || b.source == NONE {
      return a;
    }
    if a.source == NONE {
      return b;
    }
    let mut members: Vec<Val> = vec![];
    for val in [a, b] {
      match &self.sources[val.source as usize] {
        Source::Union(inner) => {
          for member in inner {
            let member = Val {
              lift: member.lift.saturating_add(val.lift),
              ..*member
            };
            if !members.contains(&member) {
              members.push(member);
            }
          }
        }
        _ if !members.contains(&val) => members.push(val),
        _ => {}
      }
    }
    if members.len() > MAX_UNION {
      for member in members {
        self.whole(member);
      }
      return Val::NONE;
    }
    Val {
      source: self.source(Source::Union(members)),
      lift: 0,
      def: NONE,
    }
  }

  /// The list of values like `val`.
  fn listed(&mut self, val: Val) -> Val {
    let val = self.plain(val);
    if val.source == NONE {
      return val;
    }
    if val.lift == u8::MAX {
      self.whole(val);
      return Val::NONE;
    }
    Val { lift: val.lift + 1, ..val }
  }

  /// An item of `val`: of a list, or the value itself when it is known to be no list.
  fn items(&mut self, val: Val) -> Val {
    let val = self.plain(val);
    if val.source == NONE {
      return val;
    }
    if val.lift > 0 {
      return Val { lift: val.lift - 1, ..val };
    }
    match &self.sources[val.source as usize] {
      Source::Path(path) => {
        let path = *path;
        let ty = self.paths[path as usize].ty;
        match self.typing.types.kind(ty) {
          Kind::List(item) => {
            let item = *item;
            let items = self.intern(path, None, item);
            self.of_path(items, 0)
          }
          Kind::Any | Kind::Null => {
            let items = self.intern(path, None, ANY);
            self.of_path(items, 0)
          }
          // a value that is no list is the list of itself
          _ => val,
        }
      }
      Source::Record(_) => val,
      Source::Union(members) => {
        let members = members.clone();
        let mut items = Val::NONE;
        for member in members {
          let item = self.items(member);
          items = self.union(items, item);
        }
        items
      }
    }
  }

  /// The entry `name` of `val`: of a context, or of the contexts of a list.
  fn entry(&mut self, val: Val, name: &Name) -> Val {
    let val = self.plain(val);
    if val.source == NONE {
      return val;
    }
    match &self.sources[val.source as usize] {
      Source::Path(path) => {
        let mut path = *path;
        let mut lift = val.lift;
        // a list gives the list of the entries of its items
        for _ in 0..8 {
          let ty = self.paths[path as usize].ty;
          match self.typing.types.kind(ty) {
            Kind::List(item) => {
              let item = *item;
              path = self.intern(path, None, item);
              if lift == u8::MAX {
                let val = self.of_path(path, 0);
                self.whole(val);
                return Val::NONE;
              }
              lift += 1;
            }
            Kind::Context(_) | Kind::Any | Kind::Null => {
              // the segment is the key as the context writes it
              let (key, member) = self.key(ty, name).unwrap_or_else(|| (name.clone(), ANY));
              let entry = self.intern(path, Some(key), member);
              return self.of_path(entry, lift);
            }
            // a property of a value that has no entries (the year of a date): of the value;
            // of an item of a list of the scope also the entry, which another item can have
            _ => {
              let value = self.of_path(path, lift);
              if self.paths[path as usize].in_list && !self.typing.outlined() && !matches!(self.items_have(path, name), Has::No) {
                let entry = self.intern(path, Some(name.clone()), ANY);
                let entry = self.of_path(entry, lift);
                return self.union(value, entry);
              }
              return value;
            }
          }
        }
        let val = self.of_path(path, 0);
        self.whole(val);
        Val::NONE
      }
      Source::Record(entries) => match entries.iter().rev().find(|(key, _)| is_key(key, name)).map(|(_, entry)| *entry) {
        Some(entry) if val.lift == 0 => entry,
        // the entries of the contexts of a list: a function among them is followed no further
        Some(entry) => {
          let entry = self.plain(entry);
          Val {
            lift: entry.lift.saturating_add(val.lift),
            ..entry
          }
        }
        None => Val::NONE,
      },
      Source::Union(members) => {
        let members = members.clone();
        let mut entries = Val::NONE;
        for member in members {
          let member = Val {
            lift: member.lift.saturating_add(val.lift),
            ..member
          };
          let entry = self.entry(member, name);
          entries = self.union(entries, entry);
        }
        entries
      }
    }
  }

  /// The entry that `name` reads of a context of the type `ty`: its key as the context writes it
  /// (which can be in another form than FEEL reads a name), and its type.
  fn key(&self, ty: TypeId, name: &Name) -> Option<(Name, TypeId)> {
    let entries = self.typing.entries(ty)?;
    entries
      .iter()
      .find(|(key, _)| key == name)
      .or_else(|| entries.iter().find(|(key, _)| rheon_feel::names::is_name(key.as_str(), name.as_str())))
      .cloned()
  }

  /// Whether the values of the scope at `path`, a path below the items of a list, have an entry
  /// `name`: all of them, none of them, or some (also when there are more than [MAX_ITEMS]).
  fn items_have(&mut self, path: u32, name: &Name) -> Has {
    if let Some(known) = self.items.get(&(path, name.clone())) {
      return match known {
        Some(true) => Has::Yes,
        Some(false) => Has::No,
        None => Has::Maybe,
      };
    }
    // the segments from the name of the scope down
    let mut segments = vec![];
    let mut at = self.paths.get(path as usize);
    while let Some(node) = at {
      segments.push(node.segment.clone());
      at = self.paths.get(node.parent as usize);
    }
    segments.reverse();
    let answer = {
      let frames = self.typing.scope.frames();
      let root = match segments.first() {
        Some(Some(root)) => frames.iter().rev().find_map(|frame| frame.get_entry(root)),
        _ => None,
      };
      let mut values: Vec<&Value> = root.into_iter().collect();
      let mut known = root.is_some();
      for segment in segments.iter().skip(1) {
        let mut next = vec![];
        for value in values {
          match (segment, value) {
            // an entry of a context, or of each context of a list
            (Some(entry), Value::Context(context)) => next.extend(context.get_entry(entry)),
            (Some(entry), Value::List(items)) => next.extend(items.iter().filter_map(|item| match item {
              Value::Context(context) => context.get_entry(entry),
              _ => None,
            })),
            (Some(_), _) => {}
            // the items of a list; a value that is no list is the list of itself
            (None, Value::List(items)) => next.extend(items.iter()),
            (None, other) => next.push(other),
          }
          if next.len() > MAX_ITEMS {
            known = false;
            break;
          }
        }
        values = next;
        if !known {
          break;
        }
      }
      if known {
        let with = values
          .iter()
          .filter(|value| matches!(value, Value::Context(context) if context.get_entry(name).is_some()))
          .count();
        if with == 0 {
          Some(false)
        } else if with == values.len() {
          Some(true)
        } else {
          None
        }
      } else {
        None
      }
    };
    self.items.insert((path, name.clone()), answer);
    match answer {
      Some(true) => Has::Yes,
      Some(false) => Has::No,
      None => Has::Maybe,
    }
  }

  /// Notes that the path at `at` reads the entry `name` of `val` when `val` is known to be a
  /// context without it: one context of the scope, or one that the text makes.
  fn lacks(&mut self, val: Val, name: &Name, at: Option<(usize, usize)>) {
    // of the expression only: the text of the context is not what is asked about
    if self.mark != 0 || val.source == NONE || val.lift > 0 || val.def != NONE {
      return;
    }
    let of = match &self.sources[val.source as usize] {
      Source::Path(path) => {
        let path = *path;
        if !matches!(self.typing.types.kind(self.paths[path as usize].ty), Kind::Context(_)) {
          return;
        }
        let mut segments = vec![];
        let mut node = self.paths.get(path as usize);
        while let Some(path) = node {
          segments.push(match &path.segment {
            Some(name) => Segment::Entry(name.clone()),
            None => Segment::Items,
          });
          node = self.paths.get(path.parent as usize);
        }
        segments.reverse();
        text(&segments)
      }
      Source::Record(_) => String::new(),
      Source::Union(_) => return,
    };
    if !matches!(self.has(val, name), Has::No) {
      return;
    }
    match self.missing.iter_mut().find(|missing| missing.of == of && missing.name == *name) {
      Some(missing) => missing.places.extend(at.filter(|at| !missing.places.contains(at))),
      None => self.missing.push(MissingEntry {
        of,
        name: name.clone(),
        places: at.into_iter().collect(),
      }),
    }
  }

  /// Whether `val` has an entry `name`, as far as its source says.
  fn has(&mut self, val: Val, name: &Name) -> Has {
    if val.source == NONE || val.lift > 0 {
      return Has::Maybe;
    }
    match &self.sources[val.source as usize] {
      Source::Path(path) => {
        let (ty, in_list) = (self.paths[*path as usize].ty, self.paths[*path as usize].in_list);
        // an item of a list of the scope has the type of the first item, and another item
        // can be unlike it: the items themselves say (an outline states the type of them all)
        if in_list && !self.typing.outlined() {
          return self.items_have(*path, name);
        }
        match self.typing.types.kind(ty) {
          Kind::Context(_) => match self.key(ty, name) {
            Some(_) => Has::Yes,
            None => Has::No,
          },
          Kind::Any | Kind::Null | Kind::List(_) => Has::Maybe,
          _ => Has::No,
        }
      }
      Source::Record(entries) => {
        if entries.iter().any(|(key, _)| is_key(key, name)) {
          Has::Yes
        } else {
          Has::No
        }
      }
      Source::Union(members) => {
        let members = members.clone();
        let (mut yes, mut no) = (0, 0);
        for &member in &members {
          match self.has(member, name) {
            Has::Yes => yes += 1,
            Has::No => no += 1,
            Has::Maybe => {}
          }
        }
        if no == members.len() {
          Has::No
        } else if yes == members.len() {
          Has::Yes
        } else {
          Has::Maybe
        }
      }
    }
  }

  //----------------------------------------------------------------------------------------------
  // The walk
  //----------------------------------------------------------------------------------------------

  /// Whether the evaluation evaluated the node `id`, a part that an evaluation can leave out;
  /// always for what the text can read.
  fn ran(&self, id: u32) -> bool {
    // the functions of a text of the context that was not evaluated to note what they run
    // noted nothing: no part of them is known not to have run
    let unnoted = self.mark != 0 && self.context.is_some_and(|text| !text.noted);
    unnoted || self.seen.is_none_or(|seen| seen.ran(id | self.mark))
  }

  /// Walks the node `id`, a part that an evaluation can leave out: a part that the evaluation
  /// did not evaluate gave no value and read nothing.
  fn flow_ran(&mut self, frame: usize, id: u32) -> Val {
    if self.ran(id) { self.flow(frame, id) } else { Val::NONE }
  }

  /// Walks the node `id` and reads its value whole.
  fn read(&mut self, frame: usize, id: u32) {
    let val = self.flow(frame, id);
    self.whole(val);
  }

  /// Walks the node `id`: what its value is made of, read no further than the node itself reads.
  fn flow(&mut self, frame: usize, id: u32) -> Val {
    if !self.complete {
      return Val::NONE;
    }
    if self.depth >= MAX_DEPTH || self.steps >= MAX_STEPS {
      self.complete = false;
      return Val::NONE;
    }
    self.steps += 1;
    self.depth += 1;
    let val = self.walked(frame, id);
    self.depth -= 1;
    val
  }

  fn walked(&mut self, frame: usize, id: u32) -> Val {
    use AstNode as A;
    let unit = self.unit;
    let node = &unit.nodes[id as usize];
    let kids = unit.kids(id);
    match (node.ast, kids) {
      (A::Name(_), _) => match &node.info {
        Info::Read(read) => {
          let at = self.at(node.ast);
          self.name(frame, id, read, at)
        }
        _ => Val::NONE,
      },
      (A::QualifiedName(segments), _) => match &node.info {
        Info::Read(read) => {
          let at = self.at(node.ast);
          let mut val = self.name(frame, id, read, at);
          // of an evaluation: a name of the scope that is null or not there has no entries
          let lost = match self.sources.get(val.source as usize) {
            Some(Source::Path(path)) => self.paths[*path as usize].found != 0,
            _ => false,
          };
          let mut below = false;
          let mut base = Val::NONE;
          for segment in segments.iter().skip(1) {
            if let A::QualifiedNameSegment(name) = segment {
              base = val;
              val = self.entry(val, name);
              below = true;
            }
          }
          self.note_val(val, at);
          self.found(id, base, val);
          if lost
            && below
            && let Some(Source::Path(path)) = self.sources.get(val.source as usize)
          {
            let path = *path as usize;
            self.paths[path].found |= MISSING;
          }
          val
        }
        _ => Val::NONE,
      },
      (A::Path(_, name), &[base]) => match name.as_ref() {
        A::Name(name) => {
          let base_id = base;
          let base = self.flow(frame, base);
          self.lacks(base, name, self.at(node.ast));
          let val = self.entry(base, name);
          self.found(id, base, val);
          // of an evaluation: a read that found its base null or not there found no entry of it
          if let Some(seen) = self.seen
            && self.of_scope(base)
          {
            let named = matches!(unit.nodes[base_id as usize].ast, A::Name(_) | A::QualifiedName(_));
            let lost = seen.found(base_id | self.mark) != 0
              || (named && matches!(self.sources.get(base.source as usize), Some(Source::Path(path)) if self.paths[*path as usize].found != 0));
            if lost && let Some(Source::Path(path)) = self.sources.get(val.source as usize) {
              let path = *path as usize;
              self.paths[path].found |= MISSING;
            }
          }
          // the place of a path of the scope: an entry of a context that the text makes is
          // read where its value is written
          if !matches!(self.sources.get(base.source as usize), Some(Source::Record(_))) {
            self.note_val(val, self.at(node.ast));
          }
          val
        }
        _ => {
          self.read(frame, base);
          Val::NONE
        }
      },
      (A::Filter(_, predicate_ast), &[list, predicate]) => {
        let Info::Filter { record } = node.info else {
          self.read(frame, list);
          self.read(frame, predicate);
          return Val::NONE;
        };
        let list = self.flow(frame, list);
        let item = self.items(list);
        let items = &mut self.frames[frame].items;
        if items.len() <= record as usize {
          items.resize(record as usize + 1, Val::NONE);
        }
        items[record as usize] = item;
        let from = self.defs.len();
        self.read(frame, predicate);
        self.keep(frame, id, from);
        self.note_val(item, self.at(node.ast));
        match selects(predicate_ast) {
          Some(true) => item,
          Some(false) => self.listed(item),
          None => {
            let listed = self.listed(item);
            self.union(item, listed)
          }
        }
      }
      (A::List(_), _) => {
        let mut items = Val::NONE;
        for &kid in kids {
          let item = self.flow(frame, kid);
          let item = self.listed(item);
          items = self.union(items, item);
        }
        items
      }
      (A::Context(_), _) => self.context(frame, id),
      (A::If(..), &[condition, then, otherwise]) => {
        self.read(frame, condition);
        let then = self.flow_ran(frame, then);
        let otherwise = self.flow_ran(frame, otherwise);
        self.union(then, otherwise)
      }
      (A::And(..) | A::Or(..), &[left, right]) => {
        // the right operand only when the left one does not decide
        self.read(frame, left);
        let right = self.flow_ran(frame, right);
        self.whole(right);
        Val::NONE
      }
      (A::For(contexts, _), _) => match self.iteration(frame, id, contexts, false) {
        Some(body) => {
          let from = self.defs.len();
          let body = self.flow_ran(frame, body);
          // the results so far were read in the body: they are what the body gives
          if let Info::Iteration { record, .. } = node.info {
            let own = (frame as u32, record);
            if self.partials.contains(&own) {
              self.partials.retain(|read| *read != own);
              self.whole(body);
            }
          }
          self.keep(frame, id, from);
          self.listed(body)
        }
        None => Val::NONE,
      },
      (A::Some(contexts, _) | A::Every(contexts, _), _) => {
        let from = self.defs.len();
        if let Some(body) = self.iteration(frame, id, contexts, true) {
          let body = self.flow_ran(frame, body);
          self.whole(body);
        }
        self.keep(frame, id, from);
        Val::NONE
      }
      (A::EvaluatedExpression(_) | A::Satisfies(_), &[inner]) => self.flow(frame, inner),
      (A::FunctionDefinition(_, body), _) => match (&node.info, body.as_ref()) {
        (Info::Function { proto }, A::FunctionBody(_, false)) if *proto != NONE => {
          // the types of the parameters read nothing; the body is walked where it is invoked
          self.defs.push(Def {
            node: id,
            mark: self.mark,
            frame: frame as u32,
            escaped: false,
            recursive: false,
            kept: HashMap::new(),
            kept_items: HashMap::new(),
          });
          Val {
            source: NONE,
            lift: 0,
            def: self.defs.len() as u32 - 1,
          }
        }
        _ => self.operands(frame, kids),
      },
      (A::FunctionInvocation(_, arguments), _) => self.invocation(frame, id, arguments),
      _ => self.operands(frame, kids),
    }
  }

  /// The operands of a construct that reads them whole.
  fn operands(&mut self, frame: usize, kids: &[u32]) -> Val {
    for &kid in kids {
      self.read(frame, kid);
    }
    Val::NONE
  }

  /// What the name of the node `id` reads.
  fn name(&mut self, frame: usize, id: u32, read: &Read, at: Option<(usize, usize)>) -> Val {
    self.built_in = false;
    let unit = self.unit;
    let mut found = Val::NONE;
    let mut bound = false;
    if read.name != NONE && !read.probes.is_empty() {
      let name: &Name = &unit.names[read.name as usize];
      let special = name.as_str() == "item";
      // in the predicate of a filter: an entry of the item when it has one, innermost first.
      // What the name reads outside the filter is read too: the predicate is evaluated there
      // first (a number selects an item), and an item that is no context has no entries.
      for &record in read.probes.iter() {
        let item = self.frames[frame].items.get(record as usize).copied().unwrap_or(Val::NONE);
        match (self.has(item, name), special) {
          (Has::No, true) => {
            bound = true;
            found = self.union(found, item);
          }
          (Has::No, false) => {}
          (_, true) => {
            // the item, or its entry of that name when it is a context that has one
            bound = true;
            let entry = self.entry(item, name);
            let either = self.union(item, entry);
            found = self.union(found, either);
          }
          (_, false) => {
            bound = true;
            let entry = self.entry(item, name);
            self.note_val(entry, at);
            // what the item gave of the name: of a name alone, not of a qualified one
            if matches!(unit.nodes[id as usize].ast, AstNode::Name(_)) {
              self.found(id, item, entry);
            }
            found = self.union(found, entry);
          }
        }
      }
    }
    // an item can give the name: it is no unknown name when the scope has it not
    let probed = bound;
    let target = match read.target {
      Target::Place(place) => self.held(frame, place),
      Target::Free(free) => self.outside(frame, unit.frees[free as usize].name, at, Absent::of(probed)),
      Target::Search if read.name != NONE => 'found: {
        let mut region = unit.nodes[id as usize].region;
        while region != NONE {
          let Region { parent, kind } = unit.regions[region as usize];
          match kind {
            RegionKind::Layout { layout, visible } => {
              if let Some(place) = unit.layouts[layout as usize].find(read.name, visible) {
                break 'found self.held(frame, place);
              }
            }
            RegionKind::Item { .. } => {}
            RegionKind::Closure => break,
          }
          region = parent;
        }
        self.outside(frame, read.name, at, Absent::of(probed))
      }
      Target::Search => Val::NONE,
    };
    if found.source == NONE { target } else { self.union(found, target) }
  }

  fn held(&mut self, frame: usize, place: Place) -> Val {
    match place {
      Place::Slot(slot) => self.slot(frame, slot).map_or(Val::NONE, |held| if *held == Val::UNSET { Val::NONE } else { *held }),
      Place::Partial(record) => {
        let read = (frame as u32, record);
        if !self.partials.contains(&read) {
          self.partials.push(read);
        }
        Val::NONE
      }
    }
  }

  /// What the binder `place` of the frame `frame` holds for the function definition `def`
  /// that is written there: what it held when its construct ended, when it has ended.
  /// None for an entry of a context literal that has not its value yet.
  fn held_for(&mut self, def: u32, frame: usize, place: Place) -> Option<Val> {
    if let Place::Slot(slot) = place {
      let held = match self.defs.get(def as usize).and_then(|def| def.kept.get(&slot)) {
        Some(kept) => *kept,
        None => self.slot(frame, slot).map_or(Val::NONE, |held| *held),
      };
      return (held != Val::UNSET).then_some(held);
    }
    Some(self.held(frame, place))
  }

  /// The construct `id` of the frame `frame` ends: the function definitions written in it
  /// (those from `from` on) keep what its binders hold, and the item of a filter.
  fn keep(&mut self, frame: usize, id: u32, from: usize) {
    if self.defs.len() == from {
      return;
    }
    let unit = self.unit;
    let mut slots: Vec<(u32, Val)> = vec![];
    let mut item: Option<(u32, Val)> = None;
    match &unit.nodes[id as usize].info {
      Info::Context { layout, .. } | Info::Iteration { layout, .. } => {
        for &(_, place) in unit.layouts[*layout as usize].entries.iter() {
          if let Place::Slot(slot) = place {
            let held = self.slot(frame, slot).map_or(Val::NONE, |held| *held);
            slots.push((slot, held));
          }
        }
      }
      Info::Filter { record } => {
        let held = self.frames[frame].items.get(*record as usize).copied().unwrap_or(Val::NONE);
        item = Some((*record, held));
      }
      _ => return,
    }
    for def in self.defs[from..].iter_mut().filter(|def| def.frame as usize == frame) {
      for &(slot, held) in &slots {
        def.kept.entry(slot).or_insert(held);
      }
      if let Some((record, held)) = item {
        def.kept_items.entry(record).or_insert(held);
      }
    }
  }

  /// What the name `name` reads that the body of the frame `frame` does not bind: the nearest
  /// binder where the function is written, else the name of the scope; on the way out, an
  /// entry of the item of a filter that the function is written in, which the item can have.
  /// `absent` says what a name is that nothing there has.
  fn outside(&mut self, mut frame: usize, name: u32, at: Option<(usize, usize)>, absent: Absent) -> Val {
    let unit = self.unit;
    let mut found = Val::NONE;
    loop {
      match self.frames[frame].outer {
        // the text of the context was evaluated with no names around it
        Outer::Context => {
          if found == Val::NONE && built_in(unit.names[name as usize].as_str()).is_some() {
            self.built_in = true;
          }
          return found;
        }
        Outer::Root => {
          let name: &Name = &unit.names[name as usize];
          let read = if name.as_str() == "?" || self.typing.value(name).is_some() {
            self.root(name, at)
          } else if built_in(name.as_str()).is_some() {
            self.built_in = true;
            Val::NONE
          } else if absent == Absent::NotRead {
            Val::NONE
          } else if !self.known {
            self.root(name, at)
          } else {
            if absent == Absent::Unknown && found == Val::NONE {
              match self.unknown.iter_mut().find(|(known, _)| known == name) {
                Some((_, places)) => places.extend(at.filter(|at| !places.contains(at))),
                None => self.unknown.push((name.clone(), at.into_iter().collect())),
              }
            }
            Val::NONE
          };
          // a function definition stays one when nothing else can be read
          return if found == Val::NONE {
            read
          } else if read == Val::NONE {
            found
          } else {
            self.union(found, read)
          };
        }
        Outer::Site { frame: site, region, def } => {
          let site = site as usize;
          let mut region = region;
          while region != NONE {
            let Region { parent, kind } = unit.regions[region as usize];
            match kind {
              RegionKind::Layout { layout: index, visible } => {
                let layout = &unit.layouts[index as usize];
                let visible = if layout.kind == LayoutKind::Context { layout.entries.len() as u32 } else { visible };
                // an entry of a context literal of the text of the context that the scope holds:
                // the path of the entry
                if self.mark != 0
                  && layout.find(name, visible).is_some()
                  && let Some(prefix) = self.context.and_then(|text| text.spine.get(&index)).cloned()
                {
                  let name: Name = Name::clone(&unit.names[name as usize]);
                  let entry = self.placed_entry(&prefix, &name);
                  return if found == Val::NONE { entry } else { self.union(found, entry) };
                }
                // the nearest binder of the name that has its value is what the body reads
                if let Some(place) = layout.find(name, visible)
                  && let Some(held) = self.held_for(def, site, place)
                {
                  return if found == Val::NONE { held } else { self.union(found, held) };
                }
              }
              // written in the predicate of a filter: an entry of its item can be read
              RegionKind::Item { record } => {
                let item = match self.defs.get(def as usize).and_then(|def| def.kept_items.get(&record)) {
                  Some(kept) => *kept,
                  None => self.frames[site].items.get(record as usize).copied().unwrap_or(Val::NONE),
                };
                let name: &Name = &unit.names[name as usize];
                if absent == Absent::NotRead && name.as_str() != "item" && matches!(self.has(item, name), Has::No) {
                  region = parent;
                  continue;
                }
                let either = if name.as_str() == "item" {
                  let entry = self.entry(item, name);
                  self.union(item, entry)
                } else {
                  self.entry(item, name)
                };
                found = self.union(found, either);
              }
              RegionKind::Closure => break,
            }
            region = parent;
          }
          frame = site;
        }
      }
    }
  }

  /// A context literal: its entries, each read as far as the context is.
  fn context(&mut self, frame: usize, id: u32) -> Val {
    let unit = self.unit;
    let kids = unit.kids(id);
    let layout = match &unit.nodes[id as usize].info {
      Info::Context { layout, .. } => &unit.layouts[*layout as usize],
      _ => return self.operands(frame, kids),
    };
    for &(_, place) in layout.entries.iter() {
      self.set(frame, place, Val::UNSET);
    }
    let mut entries = vec![];
    let from = self.defs.len();
    for (position, &entry) in kids.iter().enumerate() {
      let (AstNode::ContextEntry(key, _), &[_, value]) = (unit.nodes[entry as usize].ast, unit.kids(entry)) else {
        self.read(frame, entry);
        continue;
      };
      let AstNode::ContextEntryKey(name) = key.as_ref() else {
        self.read(frame, entry);
        continue;
      };
      let val = self.flow(frame, value);
      entries.push((name.clone(), val));
      if let Some(&(_, place)) = layout.entries.get(position) {
        self.set(frame, place, val);
      }
    }
    self.keep(frame, id, from);
    Val {
      source: self.source(Source::Record(entries)),
      lift: 0,
      def: NONE,
    }
  }

  /// The variables of a `for`, `some` or `every` with the items of their domains; returns the
  /// node of the body.
  fn iteration(&mut self, frame: usize, id: u32, contexts: &AstNode, quantified: bool) -> Option<u32> {
    let unit = self.unit;
    let kids = unit.kids(id);
    let layout = match &unit.nodes[id as usize].info {
      Info::Iteration { layout, .. } => &unit.layouts[*layout as usize],
      _ => {
        self.operands(frame, kids);
        return None;
      }
    };
    for &(_, place) in layout.entries.iter() {
      self.set(frame, place, Val::NONE);
    }
    let mut kids = kids.iter().copied();
    for (level, (_, domain)) in variables(contexts, quantified).iter().enumerate() {
      let variable = match domain.len() {
        // the numbers of an interval
        2 => {
          for _ in 0..2 {
            if let Some(end) = kids.next() {
              self.read(frame, end);
            }
          }
          Val::NONE
        }
        1 => {
          let values = kids.next()?;
          let values = self.flow(frame, values);
          self.items(values)
        }
        _ => Val::NONE,
      };
      if let Some(&(_, place)) = layout.entries.get(level) {
        self.set(frame, place, variable);
      }
    }
    let body = kids.next();
    // what is left is read whole
    for kid in kids {
      self.read(frame, kid);
    }
    body
  }

  fn invocation(&mut self, frame: usize, id: u32, written: &AstNode) -> Val {
    let unit = self.unit;
    let Some((&callee, values)) = unit.kids(id).split_first() else {
      return Val::NONE;
    };
    let callee_node = &unit.nodes[callee as usize];
    let function = self.flow(frame, callee);
    // a built-in function: the name reads nothing else (no entry of an item of a filter either)
    let named_built_in = match callee_node.ast {
      AstNode::Name(name) if self.built_in && function == Val::NONE => Some(name.as_str()),
      _ => None,
    };
    self.built_in = false;
    let arguments: Vec<Val> = values.iter().map(|&value| self.flow(frame, value)).collect();
    // a function definition of the text: its body with the sources of the arguments
    if function.def != NONE && !self.defs[function.def as usize].escaped {
      let Def { node, mark, frame: site, .. } = self.defs[function.def as usize];
      if self.active.contains(&(node | mark)) {
        // it invokes itself: what this invocation gives is what its body gives, which the
        // walk of the body that is open reads whole when it ends
        self.defs[function.def as usize].recursive = true;
        for argument in arguments {
          self.whole(argument);
        }
        return Val::NONE;
      }
      if let Some(result) = self.call(function.def, node, site, &arguments, Some(written)) {
        return result;
      }
    }
    let positional = matches!(written, AstNode::PositionalParameters(_));
    let functions = arguments.iter().any(|argument| argument.def != NONE);
    if let Some(name) = named_built_in
      && positional
      && !functions
    {
      if PASSING.contains(&name) {
        return self.passed(name, &arguments);
      }
      if name == "get value"
        && let AstNode::PositionalParameters(items) = written
        && let (Some(AstNode::String(key)), &[context, _]) = (items.get(1), arguments.as_slice())
      {
        let entry = self.entry(context, &Name::from(key.as_str()));
        self.note_val(entry, self.at(unit.nodes[id as usize].ast));
        return entry;
      }
    }
    // another function: it can read all of its arguments
    self.whole(function);
    for argument in arguments {
      self.whole(argument);
    }
    Val::NONE
  }

  /// The result of a built-in function of [PASSING].
  fn passed(&mut self, name: &str, arguments: &[Val]) -> Val {
    let Some((&first, rest)) = arguments.split_first() else {
      return Val::NONE;
    };
    match name {
      // lists: the list of their items
      "concatenate" => {
        let mut all = first;
        for &list in rest {
          all = self.union(all, list);
        }
        all
      }
      // a list and items
      "append" => {
        let mut all = first;
        for &item in rest {
          let item = self.listed(item);
          all = self.union(all, item);
        }
        all
      }
      // a list, a position and an item
      "insert before" => match rest {
        &[position, item] => {
          self.whole(position);
          let item = self.listed(item);
          self.union(first, item)
        }
        _ => {
          for &argument in arguments {
            self.whole(argument);
          }
          Val::NONE
        }
      },
      // a list and positions
      _ => {
        for &argument in rest {
          self.whole(argument);
        }
        first
      }
    }
  }

  /// The body of the function definition `id`, reached in the frame `site`, with `arguments`
  /// (`written` as the text writes them; without, the parameters have no source). None when
  /// the definition is being walked already (it invokes itself).
  fn call(&mut self, def: u32, id: u32, site: u32, arguments: &[Val], written: Option<&AstNode>) -> Option<Val> {
    // the body is of the text that the definition is of
    let mark = self.defs[def as usize].mark;
    self.in_text(mark, |walk| walk.called(def, id, site, arguments, written))
  }

  fn called(&mut self, def: u32, id: u32, site: u32, arguments: &[Val], written: Option<&AstNode>) -> Option<Val> {
    let unit = self.unit;
    let node = &unit.nodes[id as usize];
    let (AstNode::FunctionDefinition(parameters, _), Info::Function { proto }) = (node.ast, &node.info) else {
      return None;
    };
    let AstNode::FormalParameters(items) = parameters.as_ref() else {
      return None;
    };
    if *proto == NONE || self.active.contains(&(id | self.mark)) || !self.complete {
      return None;
    }
    let named: Option<Vec<&Name>> = match written {
      Some(AstNode::NamedParameters(named)) => Some(
        named
          .iter()
          .filter_map(|argument| match argument {
            AstNode::NamedParameter(name, _) => match name.as_ref() {
              AstNode::ParameterName(name) => Some(name),
              _ => None,
            },
            _ => None,
          })
          .collect(),
      ),
      _ => None,
    };
    let proto = &unit.functions[*proto as usize];
    let mut bound: Vec<(u32, Val)> = Vec::with_capacity(items.len());
    let mut taken = vec![false; arguments.len()];
    for (position, item) in items.iter().enumerate() {
      if let AstNode::FormalParameter(parameter, _) = item
        && let AstNode::ParameterName(parameter) = parameter.as_ref()
      {
        let at = match &named {
          Some(names) => names.iter().position(|name| *name == parameter),
          None => Some(position),
        };
        let argument = at.and_then(|at| arguments.get(at).copied().inspect(|_| taken[at] = true));
        if let Some(&slot) = proto.params.get(position) {
          bound.push((slot, argument.unwrap_or(Val::NONE)));
        }
      }
    }
    // an argument that no parameter takes is evaluated all the same
    for (at, &argument) in arguments.iter().enumerate() {
      if !taken[at] {
        self.whole(argument);
      }
    }
    // a parameter has a type: the conversion to it reads the argument
    let typed = items
      .iter()
      .any(|item| !matches!(item, AstNode::FormalParameter(_, written) if matches!(written.as_ref(), AstNode::FeelType(rheon_feel::FeelType::Any))));
    if typed {
      for &(_, argument) in &bound {
        self.whole(argument);
      }
    }
    let body = self.enter(
      proto.binders,
      Outer::Site {
        frame: site,
        region: node.region,
        def,
      },
    );
    for (slot, argument) in bound {
      if let Some(held) = self.slot(body, slot) {
        *held = argument;
      }
    }
    self.active.push(id | self.mark);
    let result = self.flow(body, proto.body);
    if std::mem::take(&mut self.defs[def as usize].recursive) {
      self.whole(result);
    }
    self.settle(result, body);
    self.active.pop();
    self.leave();
    Some(result)
  }

  fn finish(mut self) -> Reads {
    // a function of the scope was read that is not followed: it reads the names of the context
    // it was written in
    if self.everything {
      for name in self.typing.names() {
        let read = self.root(&name, None);
        self.whole(read);
      }
    }
    let mut paths = vec![];
    for node in &self.paths {
      // the items of a list that are only passed through are said by the paths below them
      if node.segment.is_none() && !node.whole && node.has_children {
        continue;
      }
      let mut segments = vec![];
      let mut at = Some(node);
      while let Some(path) = at {
        segments.push(match &path.segment {
          Some(name) => Segment::Entry(name.clone()),
          None => Segment::Items,
        });
        at = self.paths.get(path.parent as usize);
      }
      segments.reverse();
      let mut places: Vec<(usize, usize)> = node.places.iter().map(|&(start, end)| (start as usize, end as usize)).collect();
      places.sort_unstable();
      let mut exact: Vec<(usize, usize)> = node.exact.iter().map(|&(start, end)| (start as usize, end as usize)).collect();
      exact.sort_unstable();
      // the items of a list of the scope have the type of its first item: not for certain
      let feel_type = if node.in_list && !self.typing.outlined() {
        rheon_feel::FeelType::Any
      } else {
        self.typing.types.simple(node.ty)
      };
      // what a read found is said of a path only where the scope has such a value: one read
      // can be of several paths, and found it at one of them
      let mut found = node.found;
      if found != 0 {
        let mut budget = MAX_HOLES;
        let root = match segments.first() {
          Some(Segment::Entry(name)) => self.typing.scope.get_value(name),
          _ => None,
        };
        found &= match &root {
          Some(root) => holes(root, &segments[1..], &mut budget),
          None => MISSING,
        };
      }
      paths.push(ReadPath {
        segments,
        whole: node.whole,
        places,
        exact,
        feel_type,
        null: found & NULL != 0,
        missing: found & MISSING != 0,
      });
    }
    // in the order of the text, then of the paths
    paths.sort_by(|a, b| {
      let first = |path: &ReadPath| path.places.first().copied().unwrap_or((usize::MAX, usize::MAX));
      first(a).cmp(&first(b)).then_with(|| text(&a.segments).cmp(&text(&b.segments)))
    });
    let mut unknown = self.unknown;
    for (_, places) in unknown.iter_mut() {
      places.sort_unstable();
    }
    let mut missing = self.missing;
    for entry in missing.iter_mut() {
      entry.places.sort_unstable();
    }
    Reads {
      paths,
      unknown,
      missing,
      complete: self.complete,
    }
  }
}

/// Whether the values of `value` at the path `segments` have a null among them ([NULL]) and
/// whether one is not there ([MISSING]: an entry that its context has not, or an entry of a
/// value that is no context), as FEEL reads values: an entry of a list is the entry of each of
/// its items, the items of a value that is no list are the value. Both when more values would
/// be looked at than `budget`.
fn holes(value: &Value, segments: &[Segment], budget: &mut usize) -> u8 {
  if *budget == 0 {
    return NULL | MISSING;
  }
  *budget -= 1;
  let Some((segment, rest)) = segments.split_first() else {
    return if value.is_null() { NULL } else { 0 };
  };
  match (segment, value) {
    (Segment::Entry(name), Value::Context(context)) => match context.get_entry(name) {
      Some(entry) => holes(entry, rest, budget),
      None => MISSING,
    },
    (Segment::Entry(_), Value::List(items)) => items.iter().fold(0, |found, item| found | holes(item, segments, budget)),
    (Segment::Entry(_), _) => MISSING,
    (Segment::Items, Value::List(items)) => items.iter().fold(0, |found, item| found | holes(item, rest, budget)),
    (Segment::Items, other) => holes(other, rest, budget),
  }
}

/// The functions in `value`, a value of the scope at `at` (a name, or None for the items of a
/// list): where each is, into `found`. A function of several items of one list is there once.
fn functions_in<'v>(value: &'v Value, at: &mut Vec<Option<&'v Name>>, found: &mut Vec<Vec<Segment>>) {
  match value {
    Value::Context(context) => {
      for (name, entry) in context.iter() {
        at.push(Some(name));
        functions_in(entry, at, found);
        at.pop();
      }
    }
    Value::List(items) => {
      at.push(None);
      for item in items.iter() {
        functions_in(item, at, found);
      }
      at.pop();
    }
    Value::FunctionDefinition(_) => {
      let place: Vec<Segment> = at
        .iter()
        .map(|segment| match segment {
          Some(name) => Segment::Entry((*name).clone()),
          None => Segment::Items,
        })
        .collect();
      if !found.contains(&place) {
        found.push(place);
      }
    }
    _ => {}
  }
}

/// The functions in the values at the path `path` of `value`, a value of the scope at `at`, as
/// FEEL reads a path: an entry of a list is the entry of each of its items, and the items of a
/// value that is no list are the value. Where each is, into `found` ([functions_in]).
fn functions_at<'v>(value: &'v Value, path: &[Segment], at: &mut Vec<Option<&'v Name>>, found: &mut Vec<Vec<Segment>>) {
  let Some((segment, rest)) = path.split_first() else {
    return functions_in(value, at, found);
  };
  match (segment, value) {
    (_, Value::List(items)) => {
      // the entry of a list is that of its items
      let below = if matches!(segment, Segment::Items) { rest } else { path };
      at.push(None);
      for item in items.iter() {
        functions_at(item, below, at, found);
      }
      at.pop();
    }
    (Segment::Items, other) => functions_at(other, rest, at, found),
    (Segment::Entry(name), Value::Context(context)) => {
      for (key, entry) in context.iter().filter(|(key, _)| is_key(key, name)) {
        at.push(Some(key));
        functions_at(entry, rest, at, found);
        at.pop();
      }
    }
    (Segment::Entry(_), _) => {}
  }
}

/// Whether `key`, a key of a context that the text makes, is the entry that `name` reads: the
/// key of this text, or a key written in another form that is the same name.
fn is_key(key: &Name, name: &Name) -> bool {
  key == name || rheon_feel::names::is_name(key.as_str(), name.as_str())
}

/// Whether the predicate of a filter selects one item (a number) or the items it is true for
/// (a comparison, a test), as far as its text says: None when it does not.
fn selects(predicate: &AstNode) -> Option<bool> {
  use AstNode as A;
  match predicate {
    A::Numeric(..) => Some(true),
    A::Neg(inner) if matches!(inner.as_ref(), A::Numeric(..)) => Some(true),
    A::Boolean(_)
    | A::Eq(..)
    | A::Nq(..)
    | A::Lt(..)
    | A::Le(..)
    | A::Gt(..)
    | A::Ge(..)
    | A::And(..)
    | A::Or(..)
    | A::In(..)
    | A::Between(..)
    | A::InstanceOf(..)
    | A::Some(..)
    | A::Every(..) => Some(false),
    _ => None,
  }
}

/// The path as text: `loans[].payment`.
pub fn text(segments: &[Segment]) -> String {
  let mut text = String::new();
  for segment in segments {
    match segment {
      Segment::Entry(name) => {
        if !text.is_empty() {
          text.push('.');
        }
        text.push_str(&name.to_string());
      }
      Segment::Items => text.push_str("[]"),
    }
  }
  text
}
