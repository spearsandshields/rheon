//! `"reads": true` on `evaluate`, `evaluateAll` and `evaluateEach`: the paths of the context that
//! the evaluation read, in the notation of `op: "paths"`. What the evaluation did not run (the
//! branch of an `if` that was not taken, the right operand of an `and` that the left one
//! decided, the body of a loop without items) reads nothing.

use serde_json::{Value as Json, json};

fn call(request: Json) -> Json {
  serde_json::from_str(&feel_wasm::call(&request.to_string())).expect("a response that is JSON")
}

/// The paths of `reads` as text, sorted, `*` for a path that is read whole.
fn shown(response: &Json) -> Vec<String> {
  assert_eq!(response["ok"], true, "{response}");
  let mut texts: Vec<String> = response["reads"]
    .as_array()
    .unwrap_or_else(|| panic!("no reads in {response}"))
    .iter()
    .map(|path| format!("{}{}", path["text"].as_str().unwrap(), if path["whole"] == true { "*" } else { "" }))
    .collect();
  texts.sort();
  texts
}

fn reads(expression: &str, context: &Json) -> Vec<String> {
  shown(&call(json!({"op": "evaluate", "expression": expression, "context": context, "reads": true})))
}

const RATIO: &str = "if applicant.income = null then 0 else sum(loans[item.active].payment) / applicant.income";

fn loans() -> Json {
  json!([{"active": true, "payment": 100}, {"active": false, "payment": null}, {"active": true, "payment": 50}])
}

#[test]
fn an_evaluation_says_the_paths_it_read() {
  let context = json!({"applicant": {"income": 5000, "name": "ann"}, "loans": loans(), "rate": 2});
  let response = call(json!({"op": "evaluate", "expression": RATIO, "context": context, "reads": true}));
  assert_eq!(response["result"]["display"], "0.03");
  assert_eq!(shown(&response), ["applicant", "applicant.income*", "loans", "loans[].active*", "loans[].payment*"]);
  assert_eq!(response["readsComplete"], true);
  // a path is written as `paths` writes it
  let income = response["reads"].as_array().unwrap().iter().find(|path| path["text"] == "applicant.income").unwrap();
  assert_eq!(income["path"], json!(["applicant", "income"]));
  let payment = response["reads"].as_array().unwrap().iter().find(|path| path["text"] == "loans[].payment").unwrap();
  assert_eq!(payment["path"], json!(["loans", [], "payment"]));
}

#[test]
fn the_branch_that_was_not_taken_reads_nothing() {
  let context = json!({"applicant": {"income": null}, "loans": loans()});
  let response = call(json!({"op": "evaluate", "expression": RATIO, "context": context, "reads": true}));
  assert_eq!(response["result"]["display"], "0");
  assert_eq!(shown(&response), ["applicant", "applicant.income*"]);
  // `paths` lists what the text can read: both branches
  let paths = call(json!({"op": "paths", "expression": RATIO, "context": context}));
  let texts: Vec<&str> = paths["paths"].as_array().unwrap().iter().map(|path| path["text"].as_str().unwrap()).collect();
  assert!(texts.contains(&"loans[].payment"), "{texts:?}");
  // the other branch, with the same text
  assert_eq!(reads("if flag then a else b", &json!({"flag": true, "a": 1, "b": 2})), ["a*", "flag*"]);
  assert_eq!(reads("if flag then a else b", &json!({"flag": false, "a": 1, "b": 2})), ["b*", "flag*"]);
  // a condition that is no boolean takes the second branch
  assert_eq!(reads("if flag then a else b", &json!({"flag": null, "a": 1, "b": 2})), ["b*", "flag*"]);
}

#[test]
fn an_operand_that_was_not_evaluated_reads_nothing() {
  let context = json!({"flag": false, "loan": {"amount": 3}});
  assert_eq!(reads("flag and loan.amount > 1", &context), ["flag*"]);
  assert_eq!(reads("not(flag) or loan.amount > 1", &context), ["flag*"]);
  // an operand that does not decide lets the other one be read
  let context = json!({"flag": true, "loan": {"amount": 3}});
  assert_eq!(reads("flag and loan.amount > 1", &context), ["flag*", "loan", "loan.amount*"]);
  assert_eq!(reads("not(flag) or loan.amount > 1", &context), ["flag*", "loan", "loan.amount*"]);
}

#[test]
fn the_body_of_a_loop_without_items_reads_nothing() {
  let context = json!({"none": [], "full": [1, 2], "rate": 2});
  // and the items are not read: there are none
  assert_eq!(reads("for x in none return x * rate", &context), ["none", "none[]"]);
  assert_eq!(reads("for x in full return x * rate", &context), ["full", "full[]*", "rate*"]);
  assert_eq!(reads("some x in none satisfies x > rate", &context), ["none", "none[]"]);
  assert_eq!(reads("every x in full satisfies x > rate", &context), ["full", "full[]*", "rate*"]);
}

#[test]
fn a_function_reads_what_its_invocations_ran() {
  let context = json!({"a": {"x": 1, "y": 2, "z": 3}, "flag": true});
  let text = "{f: function(p) if flag then p.x else p.y, r: f(a)}.r";
  assert_eq!(reads(text, &context), ["a", "a.x*", "flag*"]);
  // a function that is never invoked reads nothing
  assert_eq!(reads("{f: function() a.z, r: if flag then 1 else f()}.r", &context), ["flag*"]);
}

#[test]
fn a_name_that_nothing_gives_is_read() {
  let context = json!({"a": {"x": 1}, "flag": false});
  assert_eq!(reads("a.x + bonus", &context), ["a", "a.x*", "bonus*"]);
  assert_eq!(reads("a.y", &context), ["a", "a.y*"]);
  // not when the evaluation did not come to it
  assert_eq!(reads("if flag then bonus else a.x", &context), ["a", "a.x*", "flag*"]);
}

#[test]
fn without_the_field_an_answer_has_no_reads() {
  let context = json!({"a": 1});
  for request in [
    json!({"op": "evaluate", "expression": "a", "context": context}),
    json!({"op": "evaluate", "expression": "a", "context": context, "reads": false}),
  ] {
    let response = call(request);
    assert_eq!(response["ok"], true);
    assert!(response.get("reads").is_none() && response.get("readsComplete").is_none(), "{response}");
  }
  let response = call(json!({"op": "evaluate", "expression": "a", "context": context, "reads": "yes"}));
  assert_eq!(response["ok"], false);
  assert_eq!(response["error"]["code"], "invalid-field");
  assert_eq!(response["error"]["message"], "'reads' must be true or false, got \"yes\"");
}

#[test]
fn the_reads_are_covered_by_the_paths() {
  let context = json!({"applicant": {"income": 5000}, "loans": loans()});
  let read = reads(RATIO, &context);
  let paths = call(json!({"op": "paths", "expression": RATIO, "context": context}));
  let listed: Vec<String> = paths["paths"]
    .as_array()
    .unwrap()
    .iter()
    .map(|path| format!("{}{}", path["text"].as_str().unwrap(), if path["whole"] == true { "*" } else { "" }))
    .collect();
  for path in &read {
    assert!(listed.contains(path), "{path} is read and is not among the paths {listed:?}");
  }
}

#[test]
fn unary_tests_read_the_tested_value() {
  let response = call(json!({"op": "evaluate", "dialect": "unaryTests", "expression": "> limit", "input": 5, "context": {"limit": 3, "other": 1}, "reads": true}));
  assert_eq!(response["result"]["display"], "true");
  assert_eq!(shown(&response), ["?*", "limit*"]);
}

#[test]
fn each_answer_of_several_has_its_reads() {
  let all = call(json!({"op": "evaluateAll", "reads": true, "context": {"flag": true, "a": 1, "b": 2},
    "evaluations": [{"expression": "if flag then a else b"}, {"expression": "b"}, {"expression": "1 +"}]}));
  assert_eq!(all["ok"], true, "{all}");
  assert_eq!(shown(&all["results"][0]), ["a*", "flag*"]);
  assert_eq!(shown(&all["results"][1]), ["b*"]);
  assert_eq!(all["results"][2]["ok"], false);
  let each = call(json!({"op": "evaluateEach", "reads": true, "expression": "if flag then a else b",
    "entries": [{"context": {"flag": true, "a": 1, "b": 2}}, {"context": {"flag": false, "a": 1, "b": 2}}, {"context": {"flag": true, "a": 1, "b": 2}}]}));
  assert_eq!(each["ok"], true, "{each}");
  assert_eq!(shown(&each["results"][0]), ["a*", "flag*"]);
  assert_eq!(shown(&each["results"][1]), ["b*", "flag*"]);
  assert_eq!(shown(&each["results"][2]), ["a*", "flag*"]);
  // without the field the answers have none
  let plain = call(json!({"op": "evaluateEach", "expression": "a", "entries": [{"context": {"a": 1}}]}));
  assert!(plain["results"][0].get("reads").is_none(), "{plain}");
}

/// The paths of `reads` at which a read found no value, as text: `path: null` where the entry
/// is there and null, `path: missing` where it is not there.
fn found(expression: &str, context: &Json) -> Vec<String> {
  let response = call(json!({"op": "evaluate", "expression": expression, "context": context, "reads": true}));
  assert_eq!(response["ok"], true, "{response}");
  let mut texts = vec![];
  for path in response["reads"].as_array().unwrap() {
    for field in ["null", "missing"] {
      assert!(path[field].is_boolean(), "{path}");
      if path[field] == true {
        texts.push(format!("{}: {field}", path["text"].as_str().unwrap()));
      }
    }
  }
  texts.sort();
  texts
}

#[test]
fn a_read_says_when_it_found_null_or_nothing() {
  let none: [&str; 0] = [];
  let applicant = |income: Json| json!({"applicant": {"income": income}, "loans": loans()});
  assert_eq!(found(RATIO, &applicant(json!(5000))), none);
  assert_eq!(found(RATIO, &applicant(Json::Null)), ["applicant.income: null"]);
  assert_eq!(found(RATIO, &json!({"applicant": {}, "loans": loans()})), ["applicant.income: missing"]);
  assert_eq!(
    found(RATIO, &json!({"applicant": null, "loans": loans()})),
    ["applicant.income: missing", "applicant: null"]
  );
  // a name that nothing gives is the path that was read: nothing is below it
  assert_eq!(found(RATIO, &json!({"loans": loans()})), ["applicant: missing"]);
  // a name
  assert_eq!(found("rate + bonus", &json!({"rate": null})), ["bonus: missing", "rate: null"]);
}

#[test]
fn an_item_that_a_filter_dropped_is_not_read() {
  let context = |loans: Json| json!({"applicant": {"income": 5000}, "loans": loans});
  let none: [&str; 0] = [];
  // the loan that is not active has a null payment: the filter drops it before the payment is read
  assert_eq!(found(RATIO, &context(loans())), none);
  // an active loan with a null payment, and one without a payment
  assert_eq!(
    found(RATIO, &context(json!([{"active": true, "payment": null}, {"active": false}]))),
    ["loans[].payment: null"]
  );
  assert_eq!(
    found(RATIO, &context(json!([{"active": true}, {"active": false, "payment": null}]))),
    ["loans[].payment: missing"]
  );
  assert_eq!(
    found(RATIO, &context(json!([{"active": true}, {"active": true, "payment": null}, {"payment": 1}]))),
    ["loans[].active: missing", "loans[].payment: missing", "loans[].payment: null"]
  );
  // the same through the variable of a loop
  let looped = "sum(for l in loans[item.active] return l.payment)";
  assert_eq!(found(looped, &context(loans())), none);
  assert_eq!(
    found(looped, &context(json!([{"active": true, "payment": null}, {"active": false}]))),
    ["loans[].payment: null"]
  );
  assert_eq!(
    found(looped, &context(json!([{"active": true}, {"active": false, "payment": null}]))),
    ["loans[].payment: missing"]
  );
  // and through a parameter of a function
  let invoked = "{f: function(l) l.payment, r: for l in loans[item.active] return f(l)}.r";
  assert_eq!(
    found(invoked, &context(json!([{"active": true, "payment": null}, {"active": false}]))),
    ["loans[].payment: null"]
  );
  // an entry of the item that the predicate names
  assert_eq!(
    found("loans[active].payment", &context(json!([{"active": null, "payment": 1}, {"active": true, "payment": 2}]))),
    ["loans[].active: null"]
  );
}

#[test]
fn an_entry_of_each_item_of_a_list_is_read() {
  let context = json!({"loans": [{"payment": 1}, {"payment": null}, {}]});
  assert_eq!(found("loans.payment", &context), ["loans[].payment: missing", "loans[].payment: null"]);
  assert_eq!(found("loans[1].payment", &context), Vec::<String>::new());
  assert_eq!(found("loans[2].payment", &context), ["loans[].payment: null"]);
  assert_eq!(found("loans[3].payment", &context), ["loans[].payment: missing"]);
}

/// A context written as FEEL, with functions that read its entries.
const WRITTEN: &str = r#"{
  rate: 2, cap: 10, unused: 5,
  applicant: {income: null, age: 30},
  fee: function(x) if x > cap then cap else x * rate,
  income: function(a) a.income,
  limits: {low: 1, high: 9, within: function(x) x >= low and x <= high and cap > 0}
}"#;

fn written(op: &str, expression: &str, context: &str) -> Json {
  call(json!({"op": op, "expression": expression, "context": context, "contextFormat": "feel", "reads": op != "paths"}))
}

fn paths_of(response: &Json) -> Vec<String> {
  assert_eq!(response["ok"], true, "{response}");
  let mut texts: Vec<String> = response["paths"]
    .as_array()
    .unwrap()
    .iter()
    .map(|path| format!("{}{}", path["text"].as_str().unwrap(), if path["whole"] == true { "*" } else { "" }))
    .collect();
  texts.sort();
  texts
}

#[test]
fn a_function_of_the_context_reads_what_its_body_ran() {
  // the entries that the body read, and no other name of the context
  let response = written("evaluate", "fee(3)", WRITTEN);
  assert_eq!(response["result"]["display"], "6");
  assert_eq!(shown(&response), ["cap*", "fee", "rate*"]);
  // the branch that the invocation did not take reads nothing
  let response = written("evaluate", "fee(30)", WRITTEN);
  assert_eq!(response["result"]["display"], "10");
  assert_eq!(shown(&response), ["cap*", "fee"]);
  // an argument is read as far as the body reads its parameter
  let response = written("evaluate", "income(applicant)", WRITTEN);
  assert_eq!(found_in(&response), ["applicant", "applicant.income* null", "income"]);
  // a function of a context of the context reads the entries of both
  let response = written("evaluate", "limits.within(5)", WRITTEN);
  assert_eq!(shown(&response), ["cap*", "limits", "limits.high*", "limits.low*", "limits.within"]);
  let response = written("evaluate", "limits.within(0)", WRITTEN);
  assert_eq!(shown(&response), ["limits", "limits.low*", "limits.within"]);
}

#[test]
fn the_paths_follow_a_function_of_the_context() {
  assert_eq!(paths_of(&written("paths", "fee(3)", WRITTEN)), ["cap*", "fee", "rate*"]);
  assert_eq!(paths_of(&written("paths", "income(applicant)", WRITTEN)), ["applicant", "applicant.income*", "income"]);
  // a function that is read as a value can be invoked by what reads it: with any argument
  assert_eq!(paths_of(&written("paths", "[fee]", WRITTEN)), ["cap*", "fee*", "rate*"]);
  // a function that invokes another one, and itself
  let context = "{base: 1, step: 2, other: 3, sum: function(n) if n <= 0 then base else step + sum(n - 1), twice: function(n) sum(n) * 2}";
  assert_eq!(paths_of(&written("paths", "twice(3)", context)), ["base*", "step*", "sum", "twice"]);
  let response = written("evaluate", "twice(3)", context);
  assert_eq!(response["result"]["display"], "14");
  assert_eq!(shown(&response), ["base*", "step*", "sum", "twice"]);
}

#[test]
fn a_function_that_the_text_does_not_place_reads_every_name() {
  // a function in a list, and one that an entry copies: where their values are is not written
  let context = "{l: [1, function() top], top: 1, other: 2}";
  assert_eq!(paths_of(&written("paths", "l[2]()", context)), ["l*", "l[]*", "other*", "top*"]);
  assert_eq!(shown(&written("evaluate", "l[2]()", context)), ["l*", "l[]*", "other*", "top*"]);
  let context = "{top: 1, f: function() top, m: f, other: 2}";
  assert_eq!(paths_of(&written("paths", "m()", context)), ["f*", "m*", "other*", "top*"]);
  // a function inside a value that is read whole
  let context = "{top: 1, a: {g: function() top}, b: {l: [function() top]}, other: 2}";
  assert_eq!(paths_of(&written("paths", "get value(a, \"g\" + \"\")()", context)), ["a*", "top*"]);
  assert_eq!(paths_of(&written("paths", "count([b])", context)), ["a*", "b*", "other*", "top*"]);
  // and a context without functions is read as one of data
  assert_eq!(paths_of(&written("paths", "count([b])", "{top: 1, b: {l: [1]}, other: 2}")), ["b*"]);
}

/// The paths of `reads` with what they found.
fn found_in(response: &Json) -> Vec<String> {
  assert_eq!(response["ok"], true, "{response}");
  let mut texts: Vec<String> = response["reads"]
    .as_array()
    .unwrap()
    .iter()
    .map(|path| {
      let mut text = format!("{}{}", path["text"].as_str().unwrap(), if path["whole"] == true { "*" } else { "" });
      if path["null"] == true {
        text.push_str(" null");
      }
      if path["missing"] == true {
        text.push_str(" missing");
      }
      text
    })
    .collect();
  texts.sort();
  texts
}

#[test]
fn a_function_read_as_a_value_reads_no_name_of_its_own() {
  // the parameters of a function that is passed on are no names of the context: neither as
  // names to give, nor as entries of the item of a filter that the function is written in
  let no_context = call(json!({"op": "paths", "expression": "sort(l, function(a, b) a.x < b.x)"}));
  assert_eq!(paths_of(&no_context), ["l*"]);
  let context = "{loans: [{amount: 1}, {amount: 2}]}";
  let expression = "loans[amount > count(sort([{k: 1}], function(p, q) p.k < q.k))]";
  assert_eq!(paths_of(&written("paths", expression, context)), ["loans", "loans[]*", "loans[].amount*"]);
  assert_eq!(shown(&written("evaluate", expression, context)), ["loans", "loans[]*", "loans[].amount*"]);
}
