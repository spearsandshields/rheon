//! `op: "paths"` against evaluation: an evaluation with a context that holds only what `paths`
//! lists gives what the evaluation with the whole context gives. Over the requests of the
//! identity request sets (`tools/identity/requests`) and of the corpus of the tests that have a
//! context as JSON. The context is cut down to the paths: a name that no path starts with is
//! taken out; of a value at a path that is not read whole only what the paths below it read is
//! kept (a context keeps the entries that paths name, a list its items cut down the same way,
//! a simple value stays as it is; an item of a list that no
//! path lists becomes an empty context or null). Native only: the request sets are read from the work tree.
#![cfg(not(target_arch = "wasm32"))]

use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::path::Path;

#[path = "shared/big_stack.rs"]
mod big_stack;

fn call(request: &Json) -> Json {
  serde_json::from_str(&feel_wasm::call(&sent(request).to_string())).unwrap_or(Json::Null)
}

/// A request as the engine takes it. A request of these tests can have `functions`: entries of
/// its context that are written as FEEL (each with `at`, the names of its path, and `text`).
/// Its context is then given as the text of a FEEL context: the data as literals, and those
/// entries where they are.
fn sent(request: &Json) -> Json {
  let Some(functions) = request.get("functions").and_then(Json::as_array) else {
    return request.clone();
  };
  let mut sent = request.clone();
  let fields = sent.as_object_mut().unwrap();
  fields.remove("functions");
  if let Some(context) = fields.get("context") {
    let text = written(context, functions, &mut vec![]);
    fields.insert("context".to_string(), json!(text));
    fields.insert("contextFormat".to_string(), json!("feel"));
  }
  sent
}

/// The value at the path `at` as FEEL text, with those of `functions` that are entries of it.
fn written(value: &Json, functions: &[Json], at: &mut Vec<String>) -> String {
  match value {
    Json::Object(fields) => {
      let mut entries = vec![];
      for (key, value) in fields {
        at.push(key.clone());
        entries.push(format!("{key}: {}", written(value, functions, at)));
        at.pop();
      }
      for function in functions {
        let place: Vec<&str> = function["at"].as_array().unwrap().iter().map(|name| name.as_str().unwrap()).collect();
        if let Some((name, context)) = place.split_last()
          && context.iter().eq(at.iter())
        {
          entries.push(format!("{name}: {}", function["text"].as_str().unwrap()));
        }
      }
      format!("{{{}}}", entries.join(", "))
    }
    Json::Array(items) => format!("[{}]", items.iter().map(|item| written(item, functions, at)).collect::<Vec<_>>().join(", ")),
    simple => simple.to_string(),
  }
}

/// Whether the paths that `kept` is of name the entry at `at`: it, or a value around it whole.
fn named(kept: &Kept, at: &Json) -> bool {
  let mut kept = kept;
  for name in at.as_array().unwrap() {
    if kept.whole {
      return true;
    }
    match kept.entries.get(name.as_str().unwrap()) {
      Some(entry) => kept = entry,
      None => return false,
    }
  }
  true
}

/// The requests of `value` that evaluate an expression with a context that is a JSON object.
fn collect(value: &Json, found: &mut BTreeMap<String, Json>) {
  match value {
    Json::Array(items) => items.iter().for_each(|item| collect(item, found)),
    Json::Object(fields) => {
      if let (Some(Json::String(_)), Some(Json::Object(_))) = (fields.get("expression"), fields.get("context"))
        && fields.get("contextFormat").is_none_or(|format| format == "json")
        && fields.get("op").is_none_or(|op| op == "evaluate")
      {
        let mut kept = Map::new();
        for field in ["expression", "context", "dialect", "input", "language"] {
          if let Some(given) = fields.get(field) {
            kept.insert(field.to_string(), given.clone());
          }
        }
        found.insert(Json::Object(kept.clone()).to_string(), Json::Object(kept));
      }
      fields.values().for_each(|inner| collect(inner, found));
    }
    _ => {}
  }
}

/// What the paths read below one place: whether the value there is read whole, its entries by
/// name and its items.
#[derive(Default)]
struct Kept {
  whole: bool,
  entries: BTreeMap<String, Kept>,
  items: Option<Box<Kept>>,
}

/// A key without the white space of FEEL at its ends: the engine reads a key so.
fn trimmed(key: &str) -> &str {
  key.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{200b}' | '\u{feff}' | '\u{180e}' | '\u{1680}' | '\u{2028}' | '\u{2029}'))
}

/// What stands for an item of a list that no path lists: an empty context or list for one,
/// null for a simple value.
fn unlisted(item: &Json) -> Json {
  match item {
    Json::Object(_) => json!({}),
    Json::Array(items) => Json::Array(items.iter().map(unlisted).collect()),
    _ => Json::Null,
  }
}

/// What both `a` and `b` read.
fn merged(a: &Kept, b: &Kept) -> Kept {
  let mut both = Kept {
    whole: a.whole || b.whole,
    entries: BTreeMap::new(),
    items: match (&a.items, &b.items) {
      (Some(a), Some(b)) => Some(Box::new(merged(a, b))),
      (Some(one), None) | (None, Some(one)) => Some(Box::new(merged(one, &Kept::default()))),
      (None, None) => None,
    },
  };
  for (name, kept) in a.entries.iter().chain(&b.entries) {
    let merged = match both.entries.get(name) {
      Some(other) => merged(other, kept),
      None => merged(kept, &Kept::default()),
    };
    both.entries.insert(name.clone(), merged);
  }
  both
}

/// The value cut down to what `kept` reads of it. The paths of a text alone do not know which
/// values are lists, so they are read as FEEL reads the values: the items of a value that is
/// no list are the value itself, and an entry of a list is the entry of each of its items.
fn cut(value: &Json, kept: &Kept) -> Json {
  if kept.whole {
    return value.clone();
  }
  match value {
    Json::Object(fields) => {
      // the items of a context: the context
      let kept = match &kept.items {
        Some(items) => {
          let entries = Kept {
            whole: false,
            entries: kept.entries.iter().map(|(name, kept)| (name.clone(), merged(kept, &Kept::default()))).collect(),
            items: None,
          };
          merged(&entries, items)
        }
        None => merged(kept, &Kept::default()),
      };
      if kept.whole || kept.items.is_some() {
        return cut(value, &kept);
      }
      Json::Object(
        fields
          .iter()
          .filter_map(|(key, value)| kept.entries.get(trimmed(key)).map(|kept| (key.clone(), cut(value, kept))))
          .collect(),
      )
    }
    Json::Array(items) => {
      // an item that no path lists is not given: the list keeps its length
      if kept.items.is_none() && kept.entries.is_empty() {
        return Json::Array(items.iter().map(unlisted).collect());
      }
      // an entry of a list: of its items
      let entries = Kept {
        whole: false,
        entries: kept.entries.iter().map(|(name, kept)| (name.clone(), merged(kept, &Kept::default()))).collect(),
        items: None,
      };
      let of_items = match &kept.items {
        Some(items) => merged(&entries, items),
        None => entries,
      };
      Json::Array(items.iter().map(|item| cut(item, &of_items)).collect())
    }
    // a simple value at a path that is listed is given as it is
    _ => value.clone(),
  }
}

/// The requests compared so far.
#[derive(Default)]
struct Tally {
  compared: usize,
  /// Those whose context the paths cut down.
  cut_down: usize,
  /// Those whose paths are not complete: not compared.
  incomplete: usize,
  /// Those with a value that is not null.
  values: usize,
  wrong: Vec<String>,
  /// Of the reads of evaluations: those with fewer paths than the text can read.
  narrower: usize,
  /// Of the reads of evaluations: those with a path that the paths of the text do not cover.
  uncovered: Vec<String>,
  /// Of the reads of evaluations: the paths that a read found null or not there.
  flagged: usize,
  /// Of those, the ones where the context has no null, or nothing missing, at the path.
  invented: Vec<String>,
}

/// Whether the values of `context` at the path `segments` have a null among them (`null`) and
/// whether a value is not there (`missing`): an entry that its context has not, or an entry of
/// a value that is no context. A path is read as FEEL reads values: an entry of a list is the
/// entry of each item, the items of a value that is no list are the value. `scope`: the value
/// is the scope, whose names are not there when it has none of them.
fn holes(value: &Json, segments: &[Json], scope: bool, null: &mut bool, missing: &mut bool) {
  let Some((segment, rest)) = segments.split_first() else {
    *null |= value.is_null();
    return;
  };
  match (segment.as_str(), value) {
    (Some(name), Json::Object(fields)) => match fields.iter().find(|(key, _)| trimmed(key) == name) {
      Some((_, entry)) => holes(entry, rest, false, null, missing),
      None => *missing = true,
    },
    (Some(_), Json::Array(items)) if !scope => items.iter().for_each(|item| holes(item, segments, false, null, missing)),
    (Some(_), _) => *missing = true,
    (None, Json::Array(items)) => items.iter().for_each(|item| holes(item, rest, false, null, missing)),
    (None, other) => holes(other, rest, false, null, missing),
  }
}

/// Paths as text, `*` for a path that is read whole.
fn shown(paths: &Json) -> String {
  let texts: Vec<String> = paths
    .as_array()
    .unwrap()
    .iter()
    .map(|path| format!("{}{}", path["text"].as_str().unwrap(), if path["whole"] == true { "*" } else { "" }))
    .collect();
  texts.join(", ")
}

impl Tally {
  /// Evaluates `request` with its context and with the context cut down to its paths. With
  /// `typed` the paths are asked for with the context, so that they know which values are
  /// lists; without, only for the text.
  fn check(&mut self, request: &Json, typed: bool) {
    let with = |op: &str, context: &Json| {
      let mut asked = request.clone();
      asked["op"] = json!(op);
      asked["context"] = context.clone();
      asked["now"] = json!("2026-01-01T10:00:00Z");
      call(&asked)
    };
    let context = &request["context"];
    let full = with("evaluate", context);
    let paths = if typed {
      with("paths", context)
    } else {
      let mut asked = request.clone();
      asked["op"] = json!("paths");
      asked.as_object_mut().unwrap().remove("context");
      call(&asked)
    };
    if full["ok"] != true || paths["ok"] != true {
      return;
    }
    if paths["complete"] != true {
      self.incomplete += 1;
      return;
    }
    self.compare(request, &full, &paths["paths"]);
  }

  /// Evaluates `request` with `"reads": true` and with its context cut down to the paths that
  /// the evaluation says it read; and holds the reads against the paths of the text, which
  /// cover them.
  fn check_reads(&mut self, request: &Json) {
    let mut asked = request.clone();
    asked["op"] = json!("evaluate");
    asked["now"] = json!("2026-01-01T10:00:00Z");
    let plain = call(&asked);
    asked["reads"] = json!(true);
    let full = call(&asked);
    if full["ok"] != true {
      return;
    }
    // the evaluation is the one of a request without the field
    if ["display", "type", "typed"].iter().any(|field| plain["result"][field] != full["result"][field]) || plain["diagnostics"] != full["diagnostics"] {
      self.wrong.push(format!(
        "{}\n    with reads:    {}\n    without reads: {}",
        request["expression"], full["result"], plain["result"]
      ));
      return;
    }
    if full["readsComplete"] != true {
      self.incomplete += 1;
      return;
    }
    asked["op"] = json!("paths");
    asked.as_object_mut().unwrap().remove("reads");
    let paths = call(&asked);
    if paths["ok"] == true && paths["complete"] == true {
      // a path is covered by itself among the paths of the text (read whole there when it is
      // read whole here), by a path above it that is read whole, and, when nothing below it
      // was read, by a path below it; a name that the context has not is nothing to cover
      let listed = paths["paths"].as_array().unwrap();
      let segments = |path: &Json| path["path"].as_array().unwrap().clone();
      for read in full["reads"].as_array().unwrap() {
        let own = segments(read);
        let given = own.first().and_then(Json::as_str).is_some_and(|name| request["context"].get(name).is_some());
        let covered = !given
          || listed.iter().any(|path| {
            let other = segments(path);
            (other == own && (read["whole"] != true || path["whole"] == true))
              || (path["whole"] == true && own.starts_with(&other))
              || (read["whole"] != true && other.starts_with(&own))
          });
        if !covered {
          self.uncovered.push(format!(
            "{}\n    reads {}\n    paths {}",
            request["expression"],
            shown(&full["reads"]),
            shown(&paths["paths"])
          ));
          break;
        }
      }
      self.narrower += usize::from(full["reads"].as_array().unwrap().len() < paths["paths"].as_array().unwrap().len());
    }
    // a read finds null only where the context has a null, and nothing only where it has none
    for read in full["reads"].as_array().unwrap() {
      let (mut null, mut missing) = (false, false);
      holes(&request["context"], read["path"].as_array().unwrap(), true, &mut null, &mut missing);
      self.flagged += usize::from(read["null"] == true || read["missing"] == true);
      if (read["null"] == true && !null) || (read["missing"] == true && !missing) {
        self.invented.push(format!(
          "{}\n    {} null {} missing {}, the context has null {null} missing {missing}",
          request["expression"], read["text"], read["null"], read["missing"]
        ));
      }
    }
    self.compare(request, &full, &full["reads"]);
  }

  /// Evaluates `request` with its context cut down to `paths` and holds the answer against
  /// `full`, the answer with the whole context.
  fn compare(&mut self, request: &Json, full: &Json, paths: &Json) {
    let with = |op: &str, context: &Json, functions: Option<Vec<Json>>| {
      let mut asked = request.clone();
      asked["op"] = json!(op);
      asked["context"] = context.clone();
      if let Some(functions) = functions {
        asked["functions"] = Json::Array(functions);
      }
      asked["now"] = json!("2026-01-01T10:00:00Z");
      call(&asked)
    };
    let context = &request["context"];
    let mut kept = Kept::default();
    let all = request.get("functions").and_then(Json::as_array);
    for path in paths.as_array().unwrap() {
      let mut at = &mut kept;
      for segment in path["path"].as_array().unwrap() {
        at = match segment.as_str() {
          Some(name) => at.entries.entry(name.to_string()).or_default(),
          None => at.items.get_or_insert_with(Box::default),
        };
      }
      at.whole |= path["whole"] == true;
    }
    let cut_context = cut(context, &kept);
    // an entry that is written as FEEL is given when a path names it
    let functions: Option<Vec<Json>> = all.map(|all| all.iter().filter(|function| named(&kept, &function["at"])).cloned().collect());
    let fewer = functions.as_ref().is_some_and(|kept| kept.len() < all.map_or(0, Vec::len));
    let cut_result = with("evaluate", &cut_context, functions);
    self.compared += 1;
    self.cut_down += usize::from(cut_context != *context || fewer);
    self.values += usize::from(full["result"]["isNull"] != true);
    let same = ["display", "type", "typed"].iter().all(|field| cut_result["result"][field] == full["result"][field]);
    if cut_result["ok"] != true || !same {
      self.wrong.push(format!(
        "{}\n    paths {}\n    cut to {}\n    whole: {}\n    cut:   {}",
        request["expression"],
        shown(paths),
        cut_context,
        full["result"]["display"],
        if cut_result["ok"] == true {
          cut_result["result"]["display"].to_string()
        } else {
          cut_result["error"].to_string()
        }
      ));
    }
  }
}

/// A source of numbers that gives the same numbers in every run.
struct Rng(u64);

impl Rng {
  fn below(&mut self, n: usize) -> usize {
    self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((self.0 >> 33) as usize) % n
  }

  fn pick<'t>(&mut self, of: &[&'t str]) -> &'t str {
    of[self.below(of.len())]
  }
}

const ROOTS: [&str; 8] = ["loan", "loans", "rate", "n", "flag", "label", "book", "mixed"];
const FIELDS: [&str; 10] = ["amount", "customer", "name", "age", "tags", "payments", "paid", "on", "y", "loans"];

/// A random expression over the names of [context] and the variables `bound`, at most `depth`
/// constructs deep: every construct that passes a value on, and those that read one whole.
fn expression(rng: &mut Rng, bound: &mut Vec<String>, depth: usize) -> String {
  if depth == 0 || rng.below(7) == 0 {
    return match rng.below(8) {
      0 if !bound.is_empty() => bound[rng.below(bound.len())].clone(),
      1 if !bound.is_empty() => format!("{}.{}", bound[rng.below(bound.len())], rng.pick(&FIELDS)),
      2 => (rng.below(3) + 1).to_string(),
      3 => rng.pick(&FIELDS).to_string(),
      _ => rng.pick(&ROOTS).to_string(),
    };
  }
  let depth = depth - 1;
  let e = |rng: &mut Rng, bound: &mut Vec<String>| expression(rng, bound, depth);
  let variable = format!("v{}", bound.len());
  let scoped = |rng: &mut Rng, bound: &mut Vec<String>, name: &str| {
    bound.push(name.to_string());
    let body = expression(rng, bound, depth);
    bound.pop();
    body
  };
  match rng.below(40) {
    0..=4 => format!("{}.{}", e(rng, bound), rng.pick(&FIELDS)),
    5 | 6 => format!("{}[{}]", e(rng, bound), rng.below(3) + 1),
    7 | 8 => format!("{}[{} > {}]", e(rng, bound), rng.pick(&FIELDS), e(rng, bound)),
    9 => format!("{}[item.{} = {}]", e(rng, bound), rng.pick(&FIELDS), e(rng, bound)),
    10 => format!("{}[{}]", e(rng, bound), scoped(rng, bound, "item")),
    11 | 12 => format!("(for {variable} in {} return {})", e(rng, bound), scoped(rng, bound, &variable)),
    13 => format!("(if {} then {} else {})", e(rng, bound), e(rng, bound), e(rng, bound)),
    14 => format!("{{a: {}, b: {}, c: a}}.{}", e(rng, bound), scoped(rng, bound, "a"), rng.pick(&["a", "b", "c"])),
    15 => format!("[{}, {}]", e(rng, bound), e(rng, bound)),
    16 => format!("reverse({})", e(rng, bound)),
    17 => format!("sublist({}, 1, 2)", e(rng, bound)),
    18 => format!("append({}, {})", e(rng, bound), e(rng, bound)),
    19 => format!("concatenate({}, {})", e(rng, bound), e(rng, bound)),
    20 => format!("get value({}, \"{}\")", e(rng, bound), rng.pick(&FIELDS)),
    21 => format!("(function({variable}) {})({})", scoped(rng, bound, &variable), e(rng, bound)),
    22 => format!("{{f: function({variable}) {}, r: f({})}}.r", scoped(rng, bound, &variable), e(rng, bound)),
    23 => format!(
      "{{f: function({variable}) function() {}, g: f({}), r: g()}}.r",
      scoped(rng, bound, &variable),
      e(rng, bound)
    ),
    24 => format!("sort({}, function(p, q) p.amount < q.amount)", e(rng, bound)),
    25 => format!("{}({})", rng.pick(&["count", "sum", "string", "flatten", "distinct values", "min", "max"]), e(rng, bound)),
    26 => format!("({} {} {})", e(rng, bound), rng.pick(&["=", "+", "<", "and", "in"]), e(rng, bound)),
    27 => format!("(some {variable} in {} satisfies {})", e(rng, bound), scoped(rng, bound, &variable)),
    28 => format!("insert before({}, 1, {})", e(rng, bound), e(rng, bound)),
    29 => format!("remove({}, 1)", e(rng, bound)),
    30 => format!("{{f: function(p, q) {}, r: f(q: {}, p: {})}}.r", scoped(rng, bound, "p"), e(rng, bound), e(rng, bound)),
    31 => format!("(for {variable} in {} return {{k: {}, t: partial}}.k)", e(rng, bound), scoped(rng, bound, &variable)),
    32 => format!("{{x: {}, r: {}}}.r", e(rng, bound), scoped(rng, bound, "x")),
    33 => format!("{}.{}.{}", rng.pick(&ROOTS), rng.pick(&FIELDS), rng.pick(&FIELDS)),
    // a function that invokes itself
    34 => format!(
      "{{f: function(k) if k = 0 then {} else f(k - 1).{}, r: f({})}}.r",
      e(rng, bound),
      rng.pick(&FIELDS),
      rng.below(3)
    ),
    // functions in the contexts of a list
    35 => format!("(for h in [{{f: function() {}}}, {{f: function() {}}}].f return h())", e(rng, bound), e(rng, bound)),
    // a function of a context literal, invoked after another literal used its binders again
    36 => format!("{{a: {{x: {}, f: function() x}}, b: {{y: {}}}, r: a.f()}}.r", e(rng, bound), e(rng, bound)),
    37 => format!(
      "{{a: (for x in {} return {{f: function() x}})[1], r: (for y in {} return a.f())[1]}}.r",
      e(rng, bound),
      e(rng, bound)
    ),
    // the results so far of a loop around another loop
    38 => format!(
      "(for {variable} in {} return if {variable}.amount = 3 then {variable} else {{amount: partial[1].{}, z: (for w in [1] return w)}})",
      e(rng, bound),
      rng.pick(&FIELDS)
    ),
    // a key in another form than the name that reads it
    _ => format!("get value({{\"a  b\": {}}}, \"a b\")", e(rng, bound)),
  }
}

/// A random expression as [expression] gives them, that also invokes the functions `names` of
/// the context (each with the number of its parameters) and reads them as values.
fn invoking(rng: &mut Rng, bound: &mut Vec<String>, depth: usize, names: &[(&str, usize)]) -> String {
  if names.is_empty() || depth == 0 || rng.below(3) != 0 {
    return expression(rng, bound, depth);
  }
  let depth = depth - 1;
  let (name, parameters) = names[rng.below(names.len())];
  let e = |rng: &mut Rng, bound: &mut Vec<String>| invoking(rng, bound, depth, names);
  let arguments = (0..parameters).map(|_| e(rng, bound)).collect::<Vec<_>>().join(", ");
  match rng.below(10) {
    0..=3 => format!("{name}({arguments})"),
    4 | 5 => format!("{name}({arguments}).{}", rng.pick(&FIELDS)),
    6 if parameters == 1 => format!("(for c in {} return {name}(c))", e(rng, bound)),
    7 => format!("(if {} then {name}({arguments}) else {})", e(rng, bound), e(rng, bound)),
    8 => format!("({} and {name}({arguments}) = {})", e(rng, bound), e(rng, bound)),
    // a function as a value
    _ => format!("[{name}, {}][1]({arguments})", e(rng, bound)),
  }
}

/// The context of the random expressions with nulls and without some of its entries.
fn holed() -> Json {
  let mut holed = context();
  holed["loans"][1]["amount"] = Json::Null;
  holed["loans"][2]["customer"] = Json::Null;
  holed["loans"][0]["customer"].as_object_mut().unwrap().remove("name");
  holed["loans"][0]["payments"][1]["paid"] = Json::Null;
  holed["loan"]["paid"] = Json::Null;
  holed["loan"].as_object_mut().unwrap().remove("tags");
  holed["book"]["customer"] = Json::Null;
  holed["rate"] = Json::Null;
  holed.as_object_mut().unwrap().remove("label");
  holed
}

/// A context with values of every shape: contexts in contexts, lists of contexts, lists of
/// lists, simple values, and names that are entries of items too.
fn context() -> Json {
  let loan = |amount: u32, name: &str| {
    json!({
      "amount": amount, "paid": amount.is_multiple_of(2),
      "customer": {"name": name, "age": amount + 20, "tags": ["a", name], "on": {"y": amount}},
      "payments": [{"amount": amount, "paid": true, "on": {"y": 1}}, {"amount": 2, "paid": false, "on": {"y": 2}}],
      "tags": [amount, 2], "on": {"y": 3}})
  };
  json!({
    "loan": loan(1, "ann"),
    "loans": [loan(3, "bob"), loan(1, "cy"), loan(2, "di")],
    "rate": 2, "n": [3, 1, 2], "flag": true, "label": "amount", "amount": 2, "name": "bob",
    // a list whose items are not alike: the later ones have entries that the first has not
    "mixed": [{"amount": 1}, {"amount": 2, "paid": true, "customer": {"name": "gil", "age": 5}, "on": {"y": 4}}, 3, loan(3, "hal")],
    "book": {"loans": [loan(2, "ed")], "customer": {"name": "fay", "age": 1}, "amount": 1, "y": 2}})
}

/// The same over random expressions of every construct that passes a value on, in a context
/// of every shape.
#[test]
fn a_random_evaluation_reads_no_more_than_its_paths() {
  big_stack::with_big_stack(|| {
    let count = if std::env::var_os("RHEON_FULL_TESTS").is_some() { 200_000 } else { 5_000 };
    let context = context();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut tally = Tally::default();
    let mut untyped = Tally::default();
    for _ in 0..count {
      let text = expression(&mut rng, &mut vec![], 4);
      let request = json!({"expression": text, "context": context});
      tally.check(&request, true);
      untyped.check(&request, false);
    }
    println!(
      "without the context: {} compared, {} with a context cut down, {} wrong",
      untyped.compared,
      untyped.cut_down,
      untyped.wrong.len()
    );
    for case in untyped.wrong.iter().take(30) {
      println!("{}", case.chars().take(1500).collect::<String>());
    }
    assert!(
      untyped.wrong.is_empty(),
      "{} evaluations read more than their paths, asked without the context",
      untyped.wrong.len()
    );
    let Tally {
      compared,
      cut_down,
      incomplete,
      values,
      wrong,
      ..
    } = tally;
    println!(
      "{count} expressions, {compared} compared, {cut_down} with a context cut down, {values} with a value, {incomplete} not complete, {} wrong",
      wrong.len()
    );
    for case in wrong.iter().take(30) {
      println!("{}", case.chars().take(1500).collect::<String>());
    }
    assert!(wrong.is_empty(), "{} evaluations read more than their paths", wrong.len());
    assert!(compared > count * 9 / 10 && values > count / 5, "{compared} compared, {values} with a value");
  });
}

#[test]
fn an_evaluation_reads_no_more_than_its_paths() {
  big_stack::with_big_stack(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<_> = std::fs::read_dir(root.join("../../tools/identity/requests"))
      .expect("the request sets")
      .map(|entry| entry.unwrap().path())
      .collect();
    files.push(root.join("tests/corpus/no-trap.json"));
    files.sort();
    let mut requests = BTreeMap::new();
    for file in files {
      if file.extension().is_some_and(|extension| extension == "json")
        && let Ok(read) = serde_json::from_str::<Json>(&std::fs::read_to_string(&file).unwrap())
      {
        collect(&read, &mut requests);
      }
    }
    let mut tally = Tally::default();
    for request in requests.values() {
      tally.check(request, true);
    }
    let Tally {
      compared,
      cut_down,
      incomplete,
      wrong,
      ..
    } = tally;
    println!(
      "{} requests, {compared} compared, {cut_down} with a context cut down, {incomplete} not complete, {} wrong",
      requests.len(),
      wrong.len()
    );
    for case in wrong.iter().take(25) {
      println!("{}", case.chars().take(900).collect::<String>());
    }
    assert!(wrong.is_empty(), "{} evaluations read more than their paths", wrong.len());
    assert!(compared > 400 && cut_down > 100, "{compared} compared, {cut_down} cut down");
  });
}

/// The cases that a review of the analysis found (2026-11-25), each of which the paths did not
/// cover: with the context of the random expressions, or their own.
#[test]
fn the_cases_of_the_review_read_no_more_than_their_paths() {
  big_stack::with_big_stack(|| {
    let context = context();
    let unlike = json!({"loans": [{"payment": 1}, {"payment": 2, "status": "active"}, {"payment": 4, "item": 7}]});
    let cases = [
      // a list of contexts has the type of its first item: another item has the entry
      ("loans[status = \"active\"].payment", &unlike),
      ("loans[item = 7].payment", &unlike),
      ("for l in loans return l.status", &unlike),
      // a function reads a binder whose slot a later construct used again
      ("{a: {x: loan, f: function() x}, b: {y: n}, r: a.f().amount}.r", &context),
      ("{a: (for x in loans return {f: function() x})[1], r: (for y in n return a.f().amount)[1]}.r", &context),
      ("{a: loans[(function() item)().amount = 3], b: n[item > 1], r: a[1].customer.name}.r", &context),
      // a function that invokes itself
      ("{f: function(k) if k = 0 then loan else f(k - 1).customer, r: f(1).name}.r", &context),
      ("{f: function(k) if k = 0 then loan else f(k - 1), a: f(1), r: f(0).amount}.r", &context),
      ("{f: function(k) if k = 0 then loan else count(f(k - 1).tags), r: f(1)}.r", &context),
      // a function in the contexts of a list
      ("for h in [{f: function() loan.amount}].f return h()", &context),
      // the results so far of a loop around another loop
      (
        "(for x in loans return if x.amount = 3 then x else {amount: partial[1].customer.name, z: (for y in [1] return y)})[2].amount",
        &context,
      ),
      // found by the random expressions: a function that invokes itself by a name that is
      // bound further out too, and a function that reads a name whose entry has no value yet
      ("{f: function(p) {f: function(k) if k = 0 then book else f(k - 1).loans, r: f(1)}.r, r: f(1)}.r", &context),
      (
        "{a: loans, b: {a: {x: {f: function(v) function() a, g: f(flag), r: g()}.r, f: function() x}, r: a.f()}.r}.b",
        &context,
      ),
      // a key of a context of the text in another form than the name that reads it
      ("get value({\"a  b\": loan}, \"a b\").amount", &context),
    ];
    let mut tally = Tally::default();
    let mut untyped = Tally::default();
    for (text, context) in cases {
      let request = json!({"expression": text, "context": context});
      tally.check(&request, true);
      untyped.check(&request, false);
    }
    for case in tally.wrong.iter().chain(&untyped.wrong) {
      println!("{}", case.chars().take(1500).collect::<String>());
    }
    assert!(
      tally.wrong.is_empty() && untyped.wrong.is_empty(),
      "{} with the context, {} without",
      tally.wrong.len(),
      untyped.wrong.len()
    );
    // each case gives a value, so the comparison says something
    assert_eq!((tally.compared, tally.values), (cases.len(), cases.len()));
  });
}

/// What an evaluation says it read (`"reads": true`) against evaluation: over the random
/// expressions and the requests of the request sets, an evaluation with a context that holds
/// only what the evaluation read gives what the evaluation with the whole context gives; the
/// paths of the text cover what was read; and the evaluation is the one without the field.
#[test]
fn an_evaluation_reads_no_more_than_it_says() {
  big_stack::with_big_stack(|| {
    let count = if std::env::var_os("RHEON_FULL_TESTS").is_some() { 200_000 } else { 5_000 };
    let context = context();
    // the same context with nulls and without some entries
    let holed = holed();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut tally = Tally::default();
    for round in 0..count {
      let mut text = expression(&mut rng, &mut vec![], 4);
      // the constructs that leave a part out, in their other forms too
      if round % 3 == 1 {
        text = text.replace(" and ", " or ").replace("(some ", "(every ");
      }
      tally.check_reads(&json!({"expression": text, "context": if round % 2 == 0 { &context } else { &holed }}));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<_> = std::fs::read_dir(root.join("../../tools/identity/requests"))
      .expect("the request sets")
      .map(|entry| entry.unwrap().path())
      .collect();
    files.push(root.join("tests/corpus/no-trap.json"));
    files.sort();
    let mut requests = BTreeMap::new();
    for file in files {
      if file.extension().is_some_and(|extension| extension == "json")
        && let Ok(read) = serde_json::from_str::<Json>(&std::fs::read_to_string(&file).unwrap())
      {
        collect(&read, &mut requests);
      }
    }
    for request in requests.values() {
      tally.check_reads(request);
    }
    let Tally {
      compared,
      cut_down,
      incomplete,
      values,
      wrong,
      narrower,
      uncovered,
      flagged,
      invented,
    } = tally;
    println!(
      "{count} expressions and {} requests, {compared} compared, {cut_down} with a context cut down, {values} with a value, {narrower} with fewer paths than the text reads, {incomplete} not complete, {} wrong, {} not covered; {flagged} paths found null or not there, {} of them not so in the context",
      requests.len(),
      wrong.len(),
      uncovered.len(),
      invented.len()
    );
    for case in wrong.iter().chain(&uncovered).chain(&invented).take(30) {
      println!("{}", case.chars().take(1500).collect::<String>());
    }
    assert!(wrong.is_empty(), "{} evaluations read more than they say", wrong.len());
    assert!(uncovered.is_empty(), "{} evaluations say a path that the paths of the text do not cover", uncovered.len());
    assert!(
      invented.is_empty(),
      "{} paths are said null or not there where the context has no such value",
      invented.len()
    );
    assert!(flagged > count / 10, "{flagged} paths found null or not there");
    assert!(
      compared > count * 9 / 10 && values > count / 5 && narrower > count / 20,
      "{compared} compared, {values} with a value, {narrower} narrower"
    );
  });
}

/// The same for a context that is written as FEEL, with functions among its entries: what an
/// evaluation that invokes them says it read, and what the paths of the text say, give the
/// same answer when the context holds nothing else. An entry that is a function is given when
/// a path names it; a function reads the entries of the context it is written in, so the data
/// that its body read is among the paths. Every third round has functions where the text does
/// not write them as entries (in a list, and an entry that copies one).
#[test]
fn a_function_of_the_context_reads_no_more_than_it_says() {
  big_stack::with_big_stack(|| {
    let count = if std::env::var_os("RHEON_FULL_TESTS").is_some() { 100_000 } else { 3_000 };
    let (context, holed) = (context(), holed());
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let (mut read, mut paths) = (Tally::default(), Tally::default());
    // the answers that do not list every name of the context, of those that invoke a function
    let (mut invoked, mut followed) = (0, 0);
    for round in 0..count {
      // the function of `book` invokes the two others: they do not read `book`, whose entry
      // would need its own value (the entries of a context must not depend on each other in a
      // circle, and a function needs the names that its body reads)
      let one = expression(&mut rng, &mut vec!["p".to_string()], 3).replace("book", "loan");
      let two = invoking(&mut rng, &mut vec!["p".to_string(), "q".to_string()], 3, &[("fa", 1)]).replace("book", "loan");
      let inner = invoking(&mut rng, &mut vec!["p".to_string()], 3, &[("fa", 1), ("fb", 2)]);
      let mut functions = vec![
        json!({"at": ["fa"], "text": format!("function(p) {one}")}),
        json!({"at": ["fb"], "text": format!("function(p, q) {two}")}),
        json!({"at": ["book", "fn"], "text": format!("function(p) {inner}")}),
      ];
      let mut names = vec![("fa", 1), ("fb", 2), ("book.fn", 1)];
      if round % 3 == 2 {
        let item = expression(&mut rng, &mut vec![], 2);
        functions.push(json!({"at": ["fl"], "text": format!("[function() {item}, function(p) fa(p)]")}));
        functions.push(json!({"at": ["fm"], "text": "fa"}));
        names.extend([("fl[1]", 0), ("fl[2]", 1), ("fm", 1)]);
      }
      let text = invoking(&mut rng, &mut vec![], 4, &names);
      let request = json!({"expression": text, "context": if round % 2 == 0 { &context } else { &holed }, "functions": functions});
      let before = read.compared;
      read.check_reads(&request);
      paths.check(&request, true);
      if read.compared > before && names.iter().any(|(name, _)| text.contains(&format!("{name}("))) {
        invoked += 1;
        let answer = call(&json!({"op": "evaluate", "reads": true, "expression": text, "context": request["context"], "functions": request["functions"]}));
        let whole = |name: &str| answer["reads"].as_array().unwrap().iter().any(|path| path["text"] == name && path["whole"] == true);
        followed += usize::from(!["loans", "mixed", "book"].iter().all(|name| whole(name)));
      }
    }
    println!(
      "{count} expressions; reads: {} compared, {} with a context cut down, {} with a value, {} not complete, {} narrower than the paths, {} paths with a flag; {invoked} that invoke a function, {followed} of them followed; {} wrong, {} not covered, {} flags invented",
      read.compared,
      read.cut_down,
      read.values,
      read.incomplete,
      read.narrower,
      read.flagged,
      read.wrong.len(),
      read.uncovered.len(),
      read.invented.len()
    );
    println!(
      "paths: {} compared, {} with a context cut down, {} wrong",
      paths.compared,
      paths.cut_down,
      paths.wrong.len()
    );
    for case in read.wrong.iter().chain(&read.uncovered).chain(&read.invented).chain(&paths.wrong).take(20) {
      println!("{}", case.chars().take(2500).collect::<String>());
    }
    assert!(read.wrong.is_empty(), "{} evaluations read more than they say", read.wrong.len());
    assert!(paths.wrong.is_empty(), "{} evaluations read more than their paths", paths.wrong.len());
    assert!(
      read.uncovered.is_empty(),
      "{} evaluations read a path that the paths of the text do not cover",
      read.uncovered.len()
    );
    assert!(read.invented.is_empty(), "{} paths with a flag that the context does not have", read.invented.len());
    assert!(
      read.compared > count / 2 && read.values > count / 10,
      "{} compared, {} with a value",
      read.compared,
      read.values
    );
    assert!(followed > invoked / 3 && invoked > count / 10, "{followed} of {invoked} followed");
  });
}
