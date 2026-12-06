use super::evaluator::{build_ci_phase, PhaseEvaluator};
use super::*;
use serde_json::json;
use std::collections::HashMap;

fn const_node(v: Value) -> Value {
    json!({"_type": "Constant", "value": v})
}

fn name_node(id: &str) -> Value {
    json!({"_type": "Name", "id": id})
}

#[test]
fn evaluator_covers_unary_bool_if_compare_call_and_error_paths() {
    let mut constants = HashMap::new();
    constants.insert(
        "ALLOWED".into(),
        PVal::Tuple(vec![PVal::Str("feature".into()), PVal::Int(7)]),
    );
    constants.insert(
        "ITEMS_LIST".into(),
        PVal::List(vec![PVal::Str("a".into()), PVal::Str("b".into())]),
    );
    constants.insert("ITEMS_SET".into(), PVal::Set(vec![PVal::Str("s1".into())]));
    constants.insert("PI_APPROX".into(), PVal::Float(3.5));

    let mut eval = PhaseEvaluator {
        constants: &constants,
        branch_scope: "branch/feature-agy",
        param: "branch_scope".into(),
        env: HashMap::new(),
        steps: 0,
    };

    // Constants, names, bind, lookup, truth.
    assert_eq!(
        eval.eval_expr(&const_node(json!(true))).unwrap(),
        EVal::Bool(true)
    );
    assert_eq!(
        eval.eval_expr(&const_node(Value::Null)).unwrap(),
        EVal::None
    );
    assert_eq!(
        eval.eval_expr(&const_node(json!(42))).unwrap(),
        EVal::Int(42)
    );
    assert!(eval.eval_expr(&const_node(json!(1.25))).is_err());
    assert!(eval.eval_expr(&const_node(json!([]))).is_err());
    assert!(eval.eval_expr(&name_node("branch_scope")).is_err());
    assert!(eval.eval_expr(&name_node("missing_sym")).is_err());
    assert!(eval.lookup("PI_APPROX").is_ok());

    eval.bind("local_x", EVal::Int(9)).unwrap();
    assert_eq!(eval.lookup("local_x").unwrap(), EVal::Int(9));
    assert!(eval.bind("branch_scope", EVal::Int(1)).is_err());
    assert!(eval.bind("CiPhase", EVal::Int(1)).is_err());
    assert!(eval.bind("tuple", EVal::Int(1)).is_err());
    assert!(PhaseEvaluator::truth(EVal::Int(1)).is_err());

    // UnaryOp: Not and unsupported op.
    let not_false =
        json!({"_type": "UnaryOp", "op": {"_type": "Not"}, "operand": const_node(json!(false))});
    assert_eq!(eval.eval_expr(&not_false).unwrap(), EVal::Bool(true));
    let bad_unary =
        json!({"_type": "UnaryOp", "op": {"_type": "USub"}, "operand": const_node(json!(1))});
    assert!(eval.eval_expr(&bad_unary).is_err());

    // BoolOp: And / Or short-circuit & full eval.
    let and_short = json!({
        "_type": "BoolOp",
        "op": {"_type": "And"},
        "values": [const_node(json!(false)), name_node("unknown_never_eval")]
    });
    assert_eq!(eval.eval_expr(&and_short).unwrap(), EVal::Bool(false));
    let and_true = json!({
        "_type": "BoolOp",
        "op": {"_type": "And"},
        "values": [const_node(json!(true)), const_node(json!(true))]
    });
    assert_eq!(eval.eval_expr(&and_true).unwrap(), EVal::Bool(true));
    let or_short = json!({
        "_type": "BoolOp",
        "op": {"_type": "Or"},
        "values": [const_node(json!(true)), name_node("unknown_never_eval")]
    });
    assert_eq!(eval.eval_expr(&or_short).unwrap(), EVal::Bool(true));
    let or_false = json!({
        "_type": "BoolOp",
        "op": {"_type": "Or"},
        "values": [const_node(json!(false)), const_node(json!(false))]
    });
    assert_eq!(eval.eval_expr(&or_false).unwrap(), EVal::Bool(false));

    // IfExp true and false branches.
    let if_t = json!({
        "_type": "IfExp",
        "test": const_node(json!(true)),
        "body": const_node(json!("yes")),
        "orelse": const_node(json!("no"))
    });
    assert_eq!(eval.eval_expr(&if_t).unwrap(), EVal::Str("yes".into()));
    let if_f = json!({
        "_type": "IfExp",
        "test": const_node(json!(false)),
        "body": const_node(json!("yes")),
        "orelse": const_node(json!("no"))
    });
    assert_eq!(eval.eval_expr(&if_f).unwrap(), EVal::Str("no".into()));

    // Compare: branch_scope == "main", Eq/NotEq, In/NotIn for Str/Tuple/List/Set, errors.
    let cmp_main = json!({
        "_type": "Compare",
        "left": name_node("branch_scope"),
        "ops": [{"_type": "Eq"}],
        "comparators": [const_node(json!("main"))]
    });
    assert_eq!(eval.eval_expr(&cmp_main).unwrap(), EVal::Bool(false));
    let cmp_two_params = json!({
        "_type": "Compare",
        "left": name_node("branch_scope"),
        "ops": [{"_type": "Eq"}],
        "comparators": [name_node("branch_scope")]
    });
    assert!(eval.eval_expr(&cmp_two_params).is_err());
    let cmp_multi = json!({
        "_type": "Compare",
        "left": const_node(json!(1)),
        "ops": [{"_type": "Eq"}, {"_type": "Eq"}],
        "comparators": [const_node(json!(1)), const_node(json!(1))]
    });
    assert!(eval.eval_expr(&cmp_multi).is_err());

    let in_str = json!({
        "_type": "Compare",
        "left": const_node(json!("fea")),
        "ops": [{"_type": "In"}],
        "comparators": [const_node(json!("feature"))]
    });
    assert_eq!(eval.eval_expr(&in_str).unwrap(), EVal::Bool(true));
    let not_in_list = json!({
        "_type": "Compare",
        "left": const_node(json!("c")),
        "ops": [{"_type": "NotIn"}],
        "comparators": [name_node("ITEMS_LIST")]
    });
    assert_eq!(eval.eval_expr(&not_in_list).unwrap(), EVal::Bool(true));
    let in_set = json!({
        "_type": "Compare",
        "left": const_node(json!("s1")),
        "ops": [{"_type": "In"}],
        "comparators": [name_node("ITEMS_SET")]
    });
    assert_eq!(eval.eval_expr(&in_set).unwrap(), EVal::Bool(true));
    let in_tuple = json!({
        "_type": "Compare",
        "left": const_node(json!(7)),
        "ops": [{"_type": "NotEq"}],
        "comparators": [const_node(json!(8))]
    });
    assert_eq!(eval.eval_expr(&in_tuple).unwrap(), EVal::Bool(true));
    let in_bad = json!({
        "_type": "Compare",
        "left": const_node(json!(1)),
        "ops": [{"_type": "In"}],
        "comparators": [const_node(json!(2))]
    });
    assert!(eval.eval_expr(&in_bad).is_err());
    let lt_bad = json!({
        "_type": "Compare",
        "left": const_node(json!(1)),
        "ops": [{"_type": "Lt"}],
        "comparators": [const_node(json!(2))]
    });
    assert!(eval.eval_expr(&lt_bad).is_err());

    // Call: CiPhase (positional + keyword + error cases), tuple(), unknown call.
    let ci_call = json!({
        "_type": "Call",
        "func": name_node("CiPhase"),
        "args": [const_node(json!("p1")), const_node(json!("test"))],
        "keywords": [
            {"arg": "argv", "value": {"_type": "Tuple", "elts": [const_node(json!("cargo")), const_node(json!("test"))]}},
            {"arg": "logical_gate", "value": const_node(json!("unit"))}
        ]
    });
    assert!(matches!(eval.eval_expr(&ci_call).unwrap(), EVal::Phase(_)));
    let tuple_call = json!({
        "_type": "Call",
        "func": name_node("tuple"),
        "args": [name_node("ITEMS_LIST")],
        "keywords": []
    });
    assert!(matches!(
        eval.eval_expr(&tuple_call).unwrap(),
        EVal::Tuple(_)
    ));
    assert!(eval
        .eval_expr(&json!({
            "_type": "Call",
            "func": name_node("tuple"),
            "args": [const_node(json!(1))],
            "keywords": []
        }))
        .is_err());
    assert!(eval
        .eval_expr(&json!({
            "_type": "Call",
            "func": name_node("other_fn"),
            "args": [],
            "keywords": []
        }))
        .is_err());
    assert!(eval
        .eval_expr(&json!({
            "_type": "Call",
            "func": const_node(json!("not_a_name")),
            "args": [],
            "keywords": []
        }))
        .is_err());
    assert!(eval.eval_expr(&json!({"_type": "Subscript"})).is_err());

    // build_ci_phase validation errors & checked_collection bound.
    assert!(build_ci_phase(vec![EVal::Str("a".into()); 5], vec![]).is_err());
    assert!(build_ci_phase(vec![], vec![("bad".into(), EVal::None)]).is_err());
    assert!(build_ci_phase(vec![], vec![]).is_err());
    assert!(build_ci_phase(
        vec![EVal::Int(1), EVal::Str("test".into()), EVal::Tuple(vec![])],
        vec![],
    )
    .is_err());
    assert!(PhaseEvaluator::checked_collection(vec![EVal::None; 257]).is_err());
}
