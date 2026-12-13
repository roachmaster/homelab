//! Static reachability graph traversal over parsed production Rust AST facts.

use super::ast_scan::{ProductionIndex, RegistrarDecl};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Compute the transitive set of production files reachable from production binary roots.
pub(crate) fn compute_reachable_files(index: &ProductionIndex) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    for bin in &index.bin_files {
        if visited.insert(bin.clone()) {
            queue.push_back(bin.clone());
        }
    }

    // Index non-generic defined symbols (types, consts, distinct fns) -> files defining them.
    let mut symbol_to_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut mod_to_files: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();

    for (path, facts) in &index.files {
        for ty in &facts.defined_types {
            if !is_generic_symbol(ty) {
                symbol_to_files
                    .entry(ty.clone())
                    .or_default()
                    .push(path.clone());
            }
        }
        for fn_name in &facts.defined_fns {
            if !is_generic_symbol(fn_name) {
                symbol_to_files
                    .entry(fn_name.clone())
                    .or_default()
                    .push(path.clone());
            }
        }
        for c in facts.defined_consts.keys() {
            if !is_generic_symbol(c) {
                symbol_to_files
                    .entry(c.clone())
                    .or_default()
                    .push(path.clone());
            }
        }
        if !facts.module_path.is_empty() {
            let last_mod = facts
                .module_path
                .rsplit("::")
                .next()
                .unwrap_or(&facts.module_path)
                .to_string();
            mod_to_files
                .entry((facts.crate_ident.clone(), last_mod))
                .or_default()
                .push(path.clone());
            mod_to_files
                .entry((facts.crate_ident.clone(), facts.module_path.clone()))
                .or_default()
                .push(path.clone());
        }
    }

    while let Some(current_path) = queue.pop_front() {
        let Some(current) = index.files.get(&current_path) else {
            continue;
        };
        let current_deps = index.crates.get(&current.crate_ident).map(|c| &c.deps);

        let can_reach_crate = |target_crate: &str| -> bool {
            target_crate == current.crate_ident
                || current_deps.is_some_and(|deps| deps.contains(target_crate))
        };

        // 0. Follow explicit `mod foo;` and `#[path = "..."] mod foo;` child files.
        for child in &current.child_mod_files {
            if index.files.contains_key(child) && visited.insert(child.clone()) {
                queue.push_back(child.clone());
            }
        }

        // 1. Direct `use` path targeting a crate + module/symbol.
        for use_path in &current.use_paths {
            if use_path.is_empty() {
                continue;
            }
            let first = use_path[0].as_str();
            let target_crate = if matches!(first, "crate" | "self" | "super") {
                current.crate_ident.as_str()
            } else {
                first
            };
            if !can_reach_crate(target_crate) {
                continue;
            }
            // Match module segments under target_crate.
            for seg in use_path.iter().skip(1) {
                if let Some(files) = mod_to_files.get(&(target_crate.to_string(), seg.clone())) {
                    for target in files {
                        if visited.insert(target.clone()) {
                            queue.push_back(target.clone());
                        }
                    }
                }
            }
            // Match exact multi-segment module prefix like `service::boot` or `branch_guardian::dlq`.
            let segs: Vec<&str> = use_path.iter().skip(1).map(String::as_str).collect();
            for end in 1..=segs.len() {
                let candidate = segs[..end].join("::");
                if let Some(files) = mod_to_files.get(&(target_crate.to_string(), candidate)) {
                    for target in files {
                        if visited.insert(target.clone()) {
                            queue.push_back(target.clone());
                        }
                    }
                }
            }
            // Also resolve leaf symbol within target_crate.
            if let Some(leaf) = use_path.last() {
                if !is_generic_symbol(leaf) {
                    if let Some(files) = symbol_to_files.get(leaf) {
                        for target in files {
                            if let Some(tf) = index.files.get(target) {
                                if tf.crate_ident == target_crate && visited.insert(target.clone())
                                {
                                    queue.push_back(target.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Referenced distinct symbols (functions, types, consts) in allowed crates.
        for ident in &current.referenced_idents {
            if is_generic_symbol(ident) {
                continue;
            }
            if let Some(files) = symbol_to_files.get(ident) {
                for target in files {
                    if let Some(tf) = index.files.get(target) {
                        if can_reach_crate(&tf.crate_ident) && visited.insert(target.clone()) {
                            queue.push_back(target.clone());
                        }
                    }
                }
            }
        }

        // 3. Same-crate parent/child module wiring (follow explicit module path references).
        for path_ref in &current.referenced_paths {
            let parts: Vec<&str> = path_ref.split("::").collect();
            if parts.len() >= 2 {
                let first = parts[0];
                let target_crate = if matches!(first, "crate" | "self" | "super") {
                    current.crate_ident.as_str()
                } else if index.crates.contains_key(first) {
                    first
                } else {
                    current.crate_ident.as_str()
                };
                if !can_reach_crate(target_crate) {
                    continue;
                }
                for seg in &parts {
                    if let Some(files) =
                        mod_to_files.get(&(target_crate.to_string(), (*seg).to_string()))
                    {
                        for target in files {
                            if visited.insert(target.clone()) {
                                queue.push_back(target.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    visited
}

/// Return true if a specific registrar function is actually invoked/imported from
/// a production binary (directly or transitively via reachable production files).
pub fn is_registrar_booted(index: &ProductionIndex, decl: &RegistrarDecl) -> bool {
    if decl.is_in_bin {
        return true;
    }
    if !index.reachable_files.contains(&decl.file) {
        return false;
    }
    let Some(owner_facts) = index.files.get(&decl.file) else {
        return false;
    };
    // Handle `Type::method` impl methods separately from free functions.
    if let Some((ty_name, method_name)) = decl.fn_name.split_once("::") {
        let called_in_reachable = index.reachable_files.iter().any(|p| {
            let Some(caller) = index.files.get(p) else {
                return false;
            };
            if p == &decl.file {
                // Intra-file call from another function in a reachable file.
                return caller.referenced_idents.contains(method_name)
                    && caller.defined_fns.len() > 1;
            }
            let same_crate = caller.crate_ident == owner_facts.crate_ident;
            let depends_on = index
                .crates
                .get(&caller.crate_ident)
                .is_some_and(|c| c.deps.contains(&owner_facts.crate_ident));
            if !same_crate && !depends_on {
                return false;
            }
            let mentions_ty = caller.referenced_idents.contains(ty_name)
                || caller
                    .use_paths
                    .iter()
                    .any(|u| u.last().is_some_and(|s| s == ty_name || s == "*"));
            let mentions_method = caller.referenced_idents.contains(method_name)
                || caller
                    .referenced_paths
                    .iter()
                    .any(|rp| rp.ends_with(&format!("::{method_name}")));
            (mentions_ty && mentions_method)
                || (!is_generic_symbol(method_name)
                    && caller.referenced_idents.contains(method_name))
        });
        if called_in_reachable {
            return true;
        }
    }

    let generic_fn = is_generic_symbol(&decl.fn_name);
    let mod_leaf = decl
        .module_path
        .rsplit("::")
        .next()
        .unwrap_or("")
        .to_string();
    let parent_mod = decl
        .module_path
        .rsplit_once("::")
        .map(|(p, _)| p.rsplit("::").next().unwrap_or(p).to_string())
        .unwrap_or_default();

    for path in &index.reachable_files {
        if path == &decl.file {
            continue;
        }
        let Some(caller) = index.files.get(path) else {
            continue;
        };
        let same_crate = caller.crate_ident == owner_facts.crate_ident;
        let depends_on = index
            .crates
            .get(&caller.crate_ident)
            .is_some_and(|c| c.deps.contains(&owner_facts.crate_ident));
        if !same_crate && !depends_on {
            continue;
        }
        if !generic_fn {
            if caller.referenced_idents.contains(&decl.fn_name) {
                return true;
            }
        } else {
            // For generic names (`register`, `register_with`, `new`, `build`, `build_bridge`),
            // require a qualified path or module-scoped import pointing to this registrar's
            // crate/module so unrelated crates' `register()` never cause false positives.
            let references_fn = caller.referenced_idents.contains(&decl.fn_name)
                || caller
                    .use_paths
                    .iter()
                    .any(|p| p.last().is_some_and(|s| s == &decl.fn_name));
            if !references_fn {
                continue;
            }
            let targets_module = caller.use_paths.iter().any(|p| {
                let crate_ok = if same_crate {
                    p.first().is_some_and(|s| {
                        s == "crate" || s == "super" || s == "self" || s == &owner_facts.crate_ident
                    })
                } else {
                    p.first().is_some_and(|s| s == &owner_facts.crate_ident)
                };
                if !crate_ok {
                    return false;
                }
                let has_mod = (!mod_leaf.is_empty() && p.iter().any(|s| s == &mod_leaf))
                    || (!parent_mod.is_empty() && p.iter().any(|s| s == &parent_mod))
                    || (decl.module_path.is_empty() && p.len() == 2);
                let has_fn_or_glob = p.last().is_some_and(|s| s == &decl.fn_name || s == "*")
                    || (!mod_leaf.is_empty() && p.last().is_some_and(|s| s == &mod_leaf))
                    || (!parent_mod.is_empty() && p.last().is_some_and(|s| s == &parent_mod));
                has_mod && has_fn_or_glob
            }) || caller.referenced_paths.iter().any(|rp| {
                rp.ends_with(&format!("::{}", decl.fn_name))
                    && (rp.contains(&owner_facts.crate_ident)
                        || (!mod_leaf.is_empty() && rp.contains(&mod_leaf))
                        || (!parent_mod.is_empty() && rp.contains(&parent_mod)))
            });
            if targets_module {
                return true;
            }
        }
    }

    // Also allow an intra-file caller in the *same* reachable file (e.g. a non-generic wrapper
    // like `register_repo_tools` calling `register_repo_tools_with`, or `dispatch(...)` calling
    // private `fn bridge()`) if that wrapper itself is called from a reachable production file!
    let raw_fn_ident = decl.fn_name.rsplit("::").next().unwrap_or(&decl.fn_name);
    for other_fn in &owner_facts.defined_fns {
        if other_fn == raw_fn_ident {
            continue;
        }
        let called_externally = index.reachable_files.iter().any(|p| {
            if p == &decl.file {
                return false;
            }
            let Some(caller) = index.files.get(p) else {
                return false;
            };
            if !is_generic_symbol(other_fn) {
                caller.referenced_idents.contains(other_fn)
            } else {
                let mod_leaf = decl.module_path.rsplit("::").next().unwrap_or("");
                caller.referenced_idents.contains(other_fn)
                    && !mod_leaf.is_empty()
                    && (caller.referenced_idents.contains(mod_leaf)
                        || caller
                            .use_paths
                            .iter()
                            .any(|u| u.iter().any(|s| s == mod_leaf)))
            }
        });
        if called_externally && owner_facts.referenced_idents.contains(raw_fn_ident) {
            return true;
        }
    }

    false
}

pub(crate) fn is_generic_symbol(name: &str) -> bool {
    matches!(
        name,
        "new"
            | "default"
            | "register"
            | "register_with"
            | "register_with_facade"
            | "register_with_requires"
            | "build"
            | "build_bridge"
            | "create"
            | "run"
            | "main"
            | "execute"
            | "dispatch"
            | "handle"
            | "parse"
            | "validate"
            | "load"
            | "start"
            | "stop"
            | "from"
            | "into"
            | "Config"
            | "Error"
            | "Service"
            | "Client"
            | "Store"
            | "Factory"
            | "Factories"
            | "BootError"
            | "Admission"
            | "Context"
            | "Request"
            | "Response"
            | "Result"
            | "Value"
            | "State"
            | "Handler"
            | "Builder"
            | "GROUP_ID"
            | "DESTINATION"
            | "CONTRACT_VERSION"
    )
}
