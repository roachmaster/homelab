use serde_json::Value;
use std::collections::HashMap;

use crate::publication::ci_phases::CiPhase;

use super::*;

pub(super) fn build_ci_phase(
    positional: Vec<EVal>,
    keywords: Vec<(String, EVal)>,
) -> Result<CiPhase, String> {
    const NAMES: [&str; 4] = ["phase_id", "kind", "argv", "logical_gate"];
    if positional.len() > NAMES.len() {
        return Err("Invalid CiPhase arguments in verifier policy".to_string());
    }
    let mut values: HashMap<String, EVal> = HashMap::new();
    for (name, value) in NAMES.iter().zip(positional) {
        values.insert(name.to_string(), value);
    }
    for (name, value) in keywords {
        if !NAMES.contains(&name.as_str()) || values.contains_key(&name) {
            return Err("Invalid CiPhase keyword argument in verifier policy".to_string());
        }
        values.insert(name, value);
    }
    values
        .entry("logical_gate".to_string())
        .or_insert_with(|| EVal::Str("check".to_string()));
    for name in NAMES {
        if !values.contains_key(name) {
            return Err("Missing CiPhase field in verifier policy".to_string());
        }
    }
    let invalid = || "Invalid CiPhase field in verifier policy".to_string();
    let phase_id = match values.remove("phase_id") {
        Some(EVal::Str(text)) => text,
        _ => return Err(invalid()),
    };
    let kind = match values.remove("kind") {
        Some(EVal::Str(text)) => text,
        _ => return Err(invalid()),
    };
    let argv = match values.remove("argv") {
        Some(EVal::Tuple(items)) => {
            let mut argv = Vec::new();
            for item in items {
                match item {
                    EVal::Str(text) => argv.push(text),
                    _ => return Err(invalid()),
                }
            }
            argv
        }
        _ => return Err(invalid()),
    };
    let logical_gate = match values.remove("logical_gate") {
        Some(EVal::Str(text)) => text,
        _ => return Err(invalid()),
    };
    Ok(CiPhase {
        phase_id,
        kind,
        argv,
        logical_gate,
    })
}

pub(super) struct PhaseEvaluator<'a> {
    pub(super) constants: &'a HashMap<String, PVal>,
    pub(super) branch_scope: &'a str,
    pub(super) param: String,
    pub(super) env: HashMap<String, EVal>,
    pub(super) steps: usize,
}

impl PhaseEvaluator<'_> {
    pub(super) fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > 4096 {
            return Err("Verifier event phase evaluation exceeded its step budget".to_string());
        }
        Ok(())
    }

    pub(super) fn checked_collection(items: Vec<EVal>) -> Result<Vec<EVal>, String> {
        if items.len() > 256 {
            return Err("Verifier event phase collection exceeded its bound".to_string());
        }
        Ok(items)
    }

    pub(super) fn lookup(&self, name: &str) -> Result<EVal, String> {
        if name == self.param {
            return Err(
                "Unsupported direct use of branch_scope in verifier event_phases_for_scope"
                    .to_string(),
            );
        }
        if let Some(value) = self.env.get(name) {
            return Ok(value.clone());
        }
        if let Some(value) = self.constants.get(name) {
            return Ok(eval_from_pval(value));
        }
        Err("Unknown symbol in verifier event_phases_for_scope".to_string())
    }

    pub(super) fn bind(&mut self, name: &str, value: EVal) -> Result<(), String> {
        if name == self.param || name == "CiPhase" || name == "tuple" {
            return Err("Illegal assignment target in verifier event_phases_for_scope".to_string());
        }
        self.env.insert(name.to_string(), value);
        Ok(())
    }

    pub(super) fn truth(value: EVal) -> Result<bool, String> {
        match value {
            EVal::Bool(flag) => Ok(flag),
            _ => Err("Unsupported truth value in verifier event_phases_for_scope".to_string()),
        }
    }

    pub(super) fn eval_expr(&mut self, node: &Value) -> Result<EVal, String> {
        self.tick()?;
        match ntype(node) {
            "Constant" => {
                let value = field(node, "value");
                match value {
                    Value::String(text) => Ok(EVal::Str(text.clone())),
                    Value::Bool(flag) => Ok(EVal::Bool(*flag)),
                    Value::Null => Ok(EVal::None),
                    Value::Number(number) => {
                        match number.as_i64() {
                            Some(int) => Ok(EVal::Int(int)),
                            None => Err("Unsupported constant in verifier event_phases_for_scope"
                                .to_string()),
                        }
                    }
                    _ => Err("Unsupported constant in verifier event_phases_for_scope".to_string()),
                }
            }
            "Name" => self.lookup(field(node, "id").as_str().unwrap_or_default()),
            "List" | "Tuple" => {
                let mut items = Vec::new();
                for element in field(node, "elts").as_array().cloned().unwrap_or_default() {
                    if ntype(&element) == "Starred" {
                        match self.eval_expr(field(&element, "value"))? {
                            EVal::Tuple(values) | EVal::List(values) => items.extend(values),
                            _ => {
                                return Err(
                                    "Unsupported starred value in verifier event_phases_for_scope"
                                        .to_string(),
                                )
                            }
                        }
                    } else {
                        items.push(self.eval_expr(&element)?);
                    }
                    Self::checked_collection(items.clone())?;
                }
                let items = Self::checked_collection(items)?;
                Ok(if ntype(node) == "List" {
                    EVal::List(items)
                } else {
                    EVal::Tuple(items)
                })
            }
            "BinOp" => {
                if ntype(field(node, "op")) != "Add" {
                    return Err(
                        "Unsupported binary operation in verifier event_phases_for_scope"
                            .to_string(),
                    );
                }
                let left = self.eval_expr(field(node, "left"))?;
                let right = self.eval_expr(field(node, "right"))?;
                match (left, right) {
                    (EVal::Str(a), EVal::Str(b)) => {
                        let joined = format!("{a}{b}");
                        if joined.len() > 4096 {
                            return Err(
                                "Verifier string concatenation exceeded its bound".to_string()
                            );
                        }
                        Ok(EVal::Str(joined))
                    }
                    (EVal::Tuple(mut a), EVal::Tuple(b)) => {
                        a.extend(b);
                        Ok(EVal::Tuple(Self::checked_collection(a)?))
                    }
                    (EVal::List(mut a), EVal::List(b)) => {
                        a.extend(b);
                        Ok(EVal::List(Self::checked_collection(a)?))
                    }
                    _ => Err(
                        "Unsupported binary operands in verifier event_phases_for_scope"
                            .to_string(),
                    ),
                }
            }
            "UnaryOp" => {
                if ntype(field(node, "op")) != "Not" {
                    return Err(
                        "Unsupported unary operation in verifier event_phases_for_scope"
                            .to_string(),
                    );
                }
                let operand = self.eval_expr(field(node, "operand"))?;
                Ok(EVal::Bool(!Self::truth(operand)?))
            }
            "BoolOp" => {
                let is_and = ntype(field(node, "op")) == "And";
                for value_node in field(node, "values")
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    let value = Self::truth(self.eval_expr(&value_node)?)?;
                    if is_and && !value {
                        return Ok(EVal::Bool(false));
                    }
                    if !is_and && value {
                        return Ok(EVal::Bool(true));
                    }
                }
                Ok(EVal::Bool(is_and))
            }
            "Compare" => self.eval_compare(node),
            "IfExp" => {
                let test = self.eval_expr(field(node, "test"))?;
                if Self::truth(test)? {
                    self.eval_expr(field(node, "body"))
                } else {
                    self.eval_expr(field(node, "orelse"))
                }
            }
            "Call" => self.eval_call(node),
            _ => Err("Unsupported expression in verifier event_phases_for_scope".to_string()),
        }
    }

    pub(super) fn eval_compare(&mut self, node: &Value) -> Result<EVal, String> {
        let ops = field(node, "ops").as_array().cloned().unwrap_or_default();
        let comparators = field(node, "comparators")
            .as_array()
            .cloned()
            .unwrap_or_default();
        if ops.len() != 1 || comparators.len() != 1 {
            return Err("Unsupported comparison in verifier event_phases_for_scope".to_string());
        }
        let op = ntype(&ops[0]).to_string();
        let left_node = field(node, "left").clone();
        let right_node = comparators[0].clone();
        let is_param =
            |side: &Value| ntype(side) == "Name" && field(side, "id").as_str() == Some(&self.param);
        if is_param(&left_node) || is_param(&right_node) {
            if is_param(&left_node) && is_param(&right_node) {
                return Err(
                    "Unsupported branch_scope comparison in verifier event_phases_for_scope"
                        .to_string(),
                );
            }
            if op != "Eq" && op != "NotEq" {
                return Err(
                    "Unsupported branch_scope comparison in verifier event_phases_for_scope"
                        .to_string(),
                );
            }
            let other = if is_param(&left_node) {
                self.eval_expr(&right_node)?
            } else {
                self.eval_expr(&left_node)?
            };
            if other != EVal::Str("main".to_string()) {
                return Err(
                    "Unsupported branch_scope target in verifier event_phases_for_scope"
                        .to_string(),
                );
            }
            let equal = self.branch_scope == "main";
            return Ok(EVal::Bool(if op == "Eq" { equal } else { !equal }));
        }
        let left = self.eval_expr(&left_node)?;
        let right = self.eval_expr(&right_node)?;
        match op.as_str() {
            "Eq" => Ok(EVal::Bool(left == right)),
            "NotEq" => Ok(EVal::Bool(left != right)),
            "In" | "NotIn" => {
                let found = match (&left, &right) {
                    (EVal::Str(needle), EVal::Str(haystack)) => haystack.contains(needle.as_str()),
                    (_, EVal::Tuple(items)) | (_, EVal::List(items)) | (_, EVal::Set(items)) => {
                        items.contains(&left)
                    }
                    _ => {
                        return Err(
                            "Unsupported membership test in verifier event_phases_for_scope"
                                .to_string(),
                        )
                    }
                };
                Ok(EVal::Bool(if op == "In" { found } else { !found }))
            }
            _ => Err("Unsupported comparison in verifier event_phases_for_scope".to_string()),
        }
    }

    pub(super) fn eval_call(&mut self, node: &Value) -> Result<EVal, String> {
        if ntype(field(node, "func")) != "Name" {
            return Err("Unsupported call in verifier event_phases_for_scope".to_string());
        }
        let name = field(field(node, "func"), "id")
            .as_str()
            .unwrap_or_default()
            .to_string();
        let args = field(node, "args").as_array().cloned().unwrap_or_default();
        let keywords = field(node, "keywords")
            .as_array()
            .cloned()
            .unwrap_or_default();
        match name.as_str() {
            "CiPhase" => {
                let mut positional = Vec::new();
                for arg in &args {
                    if ntype(arg) == "Starred" {
                        return Err(
                            "Unsupported CiPhase argument unpacking in verifier policy".to_string()
                        );
                    }
                    positional.push(self.eval_expr(arg)?);
                }
                let mut named = Vec::new();
                for keyword in &keywords {
                    let Some(arg_name) = field(keyword, "arg").as_str() else {
                        return Err(
                            "Unsupported CiPhase keyword unpacking in verifier policy".to_string()
                        );
                    };
                    let value = self.eval_expr(field(keyword, "value"))?;
                    named.push((arg_name.to_string(), value));
                }
                Ok(EVal::Phase(build_ci_phase(positional, named)?))
            }
            "tuple" => {
                if args.len() != 1 || !keywords.is_empty() || ntype(&args[0]) == "Starred" {
                    return Err(
                        "Unsupported tuple call in verifier event_phases_for_scope".to_string()
                    );
                }
                match self.eval_expr(&args[0])? {
                    EVal::List(items) => Ok(EVal::Tuple(items)),
                    value @ EVal::Tuple(_) => Ok(value),
                    _ => Err(
                        "Unsupported tuple argument in verifier event_phases_for_scope".to_string(),
                    ),
                }
            }
            _ => Err("Unsupported call in verifier event_phases_for_scope".to_string()),
        }
    }

    pub(super) fn exec_block(
        &mut self,
        statements: &[Value],
        allow_docstring: bool,
    ) -> Result<Option<EVal>, String> {
        for (index, statement) in statements.iter().enumerate() {
            self.tick()?;
            if index == 0
                && allow_docstring
                && ntype(statement) == "Expr"
                && const_str(field(statement, "value")).is_some()
            {
                continue;
            }
            match ntype(statement) {
                "Assign" => {
                    let targets = field(statement, "targets")
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    if targets.len() != 1 || ntype(&targets[0]) != "Name" {
                        return Err(
                            "Unsupported assignment in verifier event_phases_for_scope".to_string()
                        );
                    }
                    let value = self.eval_expr(field(statement, "value"))?;
                    let name = field(&targets[0], "id")
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.bind(&name, value)?;
                }
                "Expr" => {
                    let call = field(statement, "value");
                    let valid = ntype(call) == "Call"
                        && ntype(field(call, "func")) == "Attribute"
                        && ntype(field(field(call, "func"), "value")) == "Name"
                        && matches!(
                            field(field(call, "func"), "attr").as_str(),
                            Some("append") | Some("extend")
                        )
                        && field(call, "args")
                            .as_array()
                            .is_some_and(|args| args.len() == 1)
                        && field(call, "keywords")
                            .as_array()
                            .is_some_and(|keywords| keywords.is_empty())
                        && ntype(&field(call, "args")[0]) != "Starred";
                    if !valid {
                        return Err(
                            "Unsupported expression statement in verifier event_phases_for_scope"
                                .to_string(),
                        );
                    }
                    let target_name = field(field(field(call, "func"), "value"), "id")
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let attr = field(field(call, "func"), "attr")
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let argument = self.eval_expr(&field(call, "args")[0])?;
                    let target = self.env.get_mut(&target_name).ok_or_else(|| {
                        "Unsupported list mutation in verifier event_phases_for_scope".to_string()
                    })?;
                    let EVal::List(items) = target else {
                        return Err(
                            "Unsupported list mutation in verifier event_phases_for_scope"
                                .to_string(),
                        );
                    };
                    if attr == "append" {
                        items.push(argument);
                    } else {
                        match argument {
                            EVal::Tuple(values) | EVal::List(values) => items.extend(values),
                            _ => {
                                return Err(
                                    "Unsupported list mutation in verifier event_phases_for_scope"
                                        .to_string(),
                                )
                            }
                        }
                    }
                    Self::checked_collection(items.clone())?;
                }
                "For" => {
                    if !field(statement, "orelse")
                        .as_array()
                        .is_some_and(|orelse| orelse.is_empty())
                    {
                        return Err(
                            "Unsupported for statement in verifier event_phases_for_scope"
                                .to_string(),
                        );
                    }
                    let iterable = match self.eval_expr(field(statement, "iter"))? {
                        EVal::Tuple(items) | EVal::List(items) => items,
                        _ => {
                            return Err("Unsupported iterable in verifier event_phases_for_scope"
                                .to_string())
                        }
                    };
                    if iterable.len() > 256 {
                        return Err(
                            "Verifier event phase collection exceeded its bound".to_string()
                        );
                    }
                    let target = field(statement, "target").clone();
                    let body = field(statement, "body")
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    for item in iterable {
                        match ntype(&target) {
                            "Name" => {
                                let name = field(&target, "id")
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string();
                                self.bind(&name, item)?;
                            }
                            "Tuple" => {
                                let elts = field(&target, "elts")
                                    .as_array()
                                    .cloned()
                                    .unwrap_or_default();
                                let values = match item {
                                    EVal::Tuple(values) | EVal::List(values) => values,
                                    _ => {
                                        return Err(
                                            "Invalid verifier event phase unpacking".to_string()
                                        )
                                    }
                                };
                                if values.len() != elts.len()
                                    || elts.iter().any(|elt| ntype(elt) != "Name")
                                {
                                    return Err(
                                        "Invalid verifier event phase unpacking".to_string()
                                    );
                                }
                                for (elt, value) in elts.iter().zip(values) {
                                    let name =
                                        field(elt, "id").as_str().unwrap_or_default().to_string();
                                    self.bind(&name, value)?;
                                }
                            }
                            _ => {
                                return Err(
                                    "Unsupported loop target in verifier event_phases_for_scope"
                                        .to_string(),
                                )
                            }
                        }
                        if let Some(returned) = self.exec_block(&body, false)? {
                            return Ok(Some(returned));
                        }
                    }
                }
                "If" => {
                    let test = self.eval_expr(field(statement, "test"))?;
                    let branch = if Self::truth(test)? {
                        field(statement, "body")
                    } else {
                        field(statement, "orelse")
                    };
                    let branch = branch.as_array().cloned().unwrap_or_default();
                    if let Some(returned) = self.exec_block(&branch, false)? {
                        return Ok(Some(returned));
                    }
                }
                "Return" => {
                    let value = field(statement, "value");
                    if value.is_null() {
                        return Err(
                            "Unsupported return in verifier event_phases_for_scope".to_string()
                        );
                    }
                    return Ok(Some(self.eval_expr(value)?));
                }
                _ => {
                    return Err(
                        "Unsupported statement in verifier event_phases_for_scope".to_string()
                    )
                }
            }
        }
        Ok(None)
    }
}
