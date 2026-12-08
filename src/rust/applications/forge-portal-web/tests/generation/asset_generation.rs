#[test]
fn public_consumer_composes_registrar_factory_provider_deterministically() {
    let a = build(config());
    let b = build(config());
    assert_eq!(a, b);
    assert_eq!(a.files.len(), 5);
    let manifest: serde_json::Value = serde_json::from_slice(&a.manifest).unwrap();
    for entry in manifest["files"].as_array().unwrap() {
        let p = entry["path"].as_str().unwrap();
        assert_eq!(
            entry["sha256"].as_str().unwrap(),
            format!("{:x}", Sha256::digest(&a.files[p]))
        );
    }
}
#[test]
fn unrelated_component_document_uses_same_emitters_without_ide_business_code() {
    let mut c = config();
    c.document = Document {
        title: "Counter <example>".into(),
        subtitle: "A separate component fixture".into(),
        children: vec![
            component!(panel "counter","Counter";[component!(text "amount","0 < 1 & 2"),component!(button "increment","Increment","increment")]),
        ],
    };
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("<title>Counter &lt;example&gt;</title>"));
    assert!(html.contains("<h1>Counter &lt;example&gt;</h1>"));
    assert!(html.contains("0 &lt; 1 &amp; 2"));
    assert!(!html.contains("Project files"));
    assert!(!html.contains("onclick="));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
}
#[test]
fn yaml_is_tokens_not_raw_css_or_script() {
    for extra in [
        "script: alert(1)\n",
        "css: body{}\n",
        "html: <script>bad</script>\n",
    ] {
        assert!(Theme::parse(&(IDE_THEME.to_owned() + extra)).is_err());
    }
    assert!(Theme::parse(&theme_with("background", "red;display:none")).is_err());
    assert!(Theme::parse(&theme_with("font_px", "900")).is_err());
}
#[test]
fn stylesheet_renders_theme_values_and_keeps_responsive_overrides_in_order() {
    let mut c = config();
    c.theme_yaml = theme_with("background", "'#123456'");
    let assets = build(c);
    let css = std::str::from_utf8(&assets.files["style.css"]).unwrap();
    assert!(css.starts_with(":root{\n--bg:#123456;"));
    assert!(css.contains("content:'';"));
    assert!(css.contains(".fg-depth-64{\nmargin-inline-start:768px;}"));

    let toolbar_rules: Vec<_> = css
        .match_indices(".fg-toolbar>p{")
        .map(|(i, _)| i)
        .collect();
    let mut breakpoints = css.match_indices("@media (max-width:800px){");
    let (first_breakpoint, _) = breakpoints.next().unwrap();
    let (second_breakpoint, _) = breakpoints.next().unwrap();
    assert_eq!(toolbar_rules.len(), 3);
    assert!(toolbar_rules[0] < first_breakpoint && first_breakpoint < toolbar_rules[1]);
    assert!(toolbar_rules[1] < second_breakpoint && second_breakpoint < toolbar_rules[2]);
}
#[test]
fn rejects_collisions_action_code_and_unsafe_transport_before_factory() {
    let mut c = config();
    c.document
        .children
        .push(component!(text "workspace","collision"));
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.document
        .children
        .push(component!(button "x","X","click();evil"));
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    let h = c.transport.bindings[0].headers[0].clone();
    c.transport.bindings[0].headers.push(h);
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport.bindings[0].headers[0].name = "Authorization".into();
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport.timers[0].effect_kind = c.transport.bindings[0].kind.clone();
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport.timers[0].delay_ms = 0;
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport.bindings[0].policy.wait_for_slot_ms = Some(30_001);
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport
        .entry_actions
        .insert("mail".into(), "open_mail();".into());
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.transport.entry_actions = (0..17)
        .map(|n| (format!("screen{n}"), "open_chat".into()))
        .collect();
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.wasm[0] = 1;
    assert!(register_assets("assets", c).is_err());
}
#[test]
fn generated_main_has_no_backend_fetch_or_eval_and_one_sanitized_markdown_sink() {
    let a = build(config());
    let main = std::str::from_utf8(&a.files["main.js"]).unwrap();
    assert!(!main.contains("fetch("));
    assert!(!main.contains("eval("));
    assert_eq!(main.matches("innerHTML").count(), 1);
    assert!(main.contains("node.innerHTML=html;"));
    assert!(main.contains("setMarkdown(body,message.rendered_html)"));
    assert!(main.contains("setMarkdown(format.preview,format.html)"));
    assert!(!main.contains("outerHTML"));
    assert!(!main.contains("insertAdjacentHTML"));
    let html = std::str::from_utf8(&a.files["index.html"]).unwrap();
    assert!(!html.contains("<style"));
    assert!(!html.contains("style="));
    assert!(!html.contains("onclick="));
    let worker = std::str::from_utf8(&a.files["worker.js"]).unwrap();
    assert!(worker.contains("WebAssembly.instantiate"));
    assert!(worker.contains("/forge/v1/dispatch"));
}

#[test]
fn guarded_edit_controls_share_the_generated_workbench_with_markdown_formats() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let source = html
        .split_once("id=\"source-panel\"")
        .unwrap()
        .1
        .split_once("</section>")
        .unwrap()
        .0;
    let (controls, content) = source
        .split_once("id=\"workbench-source-content\"")
        .unwrap();
    assert!(controls.contains("data-source-wrap aria-controls=\"source-view\""));
    assert!(!content.contains("data-source-wrap"));
    assert!(source.contains("id=\"source-format\""));
    assert!(source.contains("id=\"source-pagination\""));
    assert!(!source.contains("id=\"workbench-edit-diff\""));
    assert!(html.contains("<footer class=\"fg-pane-footer\" id=\"workbench-write-footer\" hidden>"));
    assert!(!html.contains("id=\"send-chat-with-file\""));
    let css = std::str::from_utf8(&assets.files["style.css"]).unwrap();
    assert!(css.contains(".fg-source[data-wrap=true] .fg-source-line{"));
    assert!(!css.contains(".fg-diff-line"));

    let transport = ide_transport();
    let (kind, destination, result) = ("edit_write", "ide.edit_write", "edit_write_result");
    let request = transport
        .bindings
        .iter()
        .find(|binding| binding.kind == kind)
        .unwrap();
    assert!(request.csrf);
    assert_eq!(request.request_id, "request.request_id");
    assert_eq!(request.accept_events, [result]);
    assert!(request
        .headers
        .iter()
        .any(|header| header.name == "Forge-Destination"
            && header.literal.as_deref() == Some(destination)));
}

#[test]
fn application_can_change_worker_policy_without_changing_its_adapter() {
    let original = build(config());
    let mut updated = config();
    updated
        .transport
        .timers
        .iter_mut()
        .find(|timer| timer.effect_kind == "agents_watch")
        .unwrap()
        .delay_ms = 8_000;
    let polls = updated
        .transport
        .bindings
        .iter_mut()
        .find(|binding| binding.kind == "work_list")
        .unwrap();
    polls.policy.delay_ms = Some(2_000);
    polls.policy.wait_for_slot_ms = Some(6_000);
    let updated = build(updated);

    let (original_config, original_adapter) = worker_parts(&original);
    let (updated_config, updated_adapter) = worker_parts(&updated);
    assert_eq!(original_adapter, updated_adapter);
    assert_eq!(original.files["main.js"], updated.files["main.js"]);
    let timer = |config: &serde_json::Value| {
        config["timers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["effect_kind"] == "agents_watch")
            .unwrap()["delay_ms"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(timer(&original_config), 2_500);
    assert_eq!(timer(&updated_config), 8_000);
    let polls = updated_config["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|binding| binding["kind"] == "work_list")
        .unwrap();
    assert_eq!(polls["policy"]["delay_ms"], 2_000);
    assert_eq!(polls["policy"]["wait_for_slot_ms"], 6_000);
}

fn worker_parts(bundle: &AssetBundle) -> (serde_json::Value, &str) {
    let script = std::str::from_utf8(&bundle.files["worker.js"]).unwrap();
    let (config, adapter) = script.split_once('\n').unwrap();
    let config = config.strip_prefix("const CONFIG=").unwrap();
    (
        serde_json::from_str(config.strip_suffix(';').unwrap()).unwrap(),
        adapter,
    )
}

fn widget_document() -> Document {
    Document {
        title: "Collection review".into(),
        subtitle: "Independent generated component consumer".into(),
        children: vec![
            component!(screen "collection-connection", "Collection connection", false; [
                component!(text "collection-status", "Starting"),
            ]),
            component!(screen "collection-screen", "Collection", true; [
                component!(toolbar [
                    component!(select "collection-choice", "Collection", "choose_collection"),
                    component!(button "collection-load", "Load", "load_collection"),
                    component!(reload "collection-reload", "Reload"),
                ]),
                component!(layout "collection-layout"; [
                    component!(pane "collection-nav", "Items", Leading, 180, 240, 380; [
                        component!(filter "collection-filter", "Filter item names", "filter_collection"),
                        component!(tree "collection-items", "Collection items"),
                        component!(button "collection-next", "Next page", "next_collection"),
                    ]),
                    component!(pane "collection-detail", "Selected item", Main, 240, 480, 960; [
                        component!(text "collection-name", "Choose an item"),
                        component!(details "collection-properties"),
                    ]),
                    component!(pane "collection-related", "Related items", Trailing, 220, 260, 420; [
                        component!(tree "collection-relations", "Related items"),
                    ]),
                    component!(pane "collection-notes", "Notes", Bottom, 120, 160, 300; [
                        component!(text "collection-note", "No notes"),
                    ]),
                ]),
            ]),
        ],
    }
}

#[test]
fn unrelated_widget_fixture_exercises_real_macro_and_public_registrar() {
    let mut c = config();
    c.document = widget_document();
    // A distinct consumer supplies its own typed transport declarations too.
    c.transport = Transport {
        initial_event: "mount_collection".into(),
        workspace_checkpoint: None,
        preserve_workspace_chat: false,
        entry_actions: Default::default(),
        bindings: vec![RequestBinding {
            kind: "load_collection".into(),
            request_id: "request_id".into(),
            headers: vec![HeaderBinding::literal(
                "Forge-Destination",
                "collection.read",
            )],
            csrf: false,
            deadline: None,
            timeout_ms: None,
            error_events: vec![],
            accept_events: vec!["collection_loaded".into()],
            policy: RequestPolicy::default(),
        }],
        timers: vec![],
    };
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("data-protected hidden"));
    assert!(html.contains("id=\"collection-layout\""));
    assert!(html.contains("id=\"collection-nav-separator\""));
    assert!(html.contains("aria-valuemin=\"180\""));
    assert!(html.contains("aria-valuemax=\"380\""));
    assert!(html.contains("id=\"collection-nav-toggle\""));
    assert!(html.contains("id=\"collection-nav-switch\""));
    assert!(html.contains("id=\"collection-layout-reset\""));
    assert!(!html.contains("Project files"));
    assert!(!html.contains("Rust declarations"));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
    assert_eq!(
        assets.files["style.css"],
        build(config()).files["style.css"]
    );
    // Optional test-artifact output for the independent real-browser widget harness.
    if let Some(path) = std::env::var_os("FORGE_WIDGET_FIXTURE_OUTPUT") {
        let path = std::path::PathBuf::from(path);
        std::fs::create_dir_all(&path).unwrap();
        for (name, bytes) in &assets.files {
            std::fs::write(path.join(name), bytes).unwrap();
        }
    }
}

#[test]
fn rejects_invalid_pane_geometry_positions_and_generated_id_collisions() {
    for pane in [
        component!(pane "nav", "Items", Leading, 180, 160, 400; []),
        component!(pane "nav", "Items", Leading, 180, 250, 1200; []),
    ] {
        let mut c = config();
        c.document.children = vec![component!(layout "layout"; [
            pane,
            component!(pane "main", "Main", Main, 240, 480, 960; []),
        ])];
        assert!(register_assets("assets", c).is_err());
    }
    let mut c = config();
    c.document.children = vec![component!(layout "layout"; [
        component!(pane "nav", "Items", Leading, 180, 250, 400; []),
    ])];
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.document.children = vec![component!(pane "orphan", "Items", Main, 240, 480, 960; [])];
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.document
        .children
        .push(component!(text "explorer-panel-separator", "Collision"));
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    c.document
        .children
        .push(component!(text "runtime-recovery", "Collision"));
    assert!(register_assets("assets", c).is_err());
    assert!(Theme::parse(&theme_with("row_px", "1")).is_err());
    assert!(Theme::parse(&theme_with("control_px", "100")).is_err());
    assert!(Theme::parse(&theme_with("touch_px", "30")).is_err());
}

#[test]
fn presentation_adapter_is_generic_and_recovery_clears_before_resume() {
    let assets = build(config());
    let main = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    for forbidden in [
        "select_entry",
        "more_tree",
        "set_file_filter",
        "session_epoch",
        "localStorage",
        "history.pushState",
        "fetch(",
    ] {
        assert!(
            !main.contains(forbidden),
            "application semantics/unsafe storage in primitive: {forbidden}"
        );
    }
    assert_eq!(main.matches("sessionStorage.").count(), 8);
    assert!(main.contains(
        "const NAVIGATION_CACHE_KEY=document.documentElement.dataset.workspaceNavigationCache==='1'?'forge-workspace-navigation':null;"
    ));
    assert!(main.contains("const CHECKPOINT_KEY=document.documentElement.dataset.checkpointKey||null;"));
    assert!(main.contains("sessionStorage.getItem(NAVIGATION_CACHE_KEY)"));
    assert!(main.contains("sessionStorage.setItem(NAVIGATION_CACHE_KEY,cache)"));
    assert!(main.contains("sessionStorage.removeItem(NAVIGATION_CACHE_KEY)"));
    assert!(main.contains("sessionStorage.getItem(CHECKPOINT_KEY)"));
    assert!(main.contains("sessionStorage.setItem(CHECKPOINT_KEY,value)"));
    assert!(main.contains("sessionStorage.removeItem(CHECKPOINT_KEY)"));
    assert!(main.contains("sessionStorage.getItem(key)"));
    assert!(main.contains("sessionStorage.setItem(key,tab)"));
    assert!(main.contains("const key='forge-workspace-tab'"));
    assert!(main.contains("{...action,value}"));
    assert!(main.contains("window.addEventListener('pagehide',()=>{"));
    assert!(main.contains("if(leaveDialog?.open)leaveDialog.close();\n  stop();"));
    assert!(main.contains("leaving=false;\n  clearProtected();"));
    assert!(main.contains("if(old)old.terminate();clearProtected();"));
    assert!(main.contains("if(worker!==owned||fatalState)return"));
    assert!(main.contains("function fatal(message)"));
    assert!(main.contains("new ResizeObserver"));
    let worker = std::str::from_utf8(&assets.files["worker.js"]).unwrap();
    assert!(worker.contains("wasm.abi_version()!==19"));
    let manifest: serde_json::Value = serde_json::from_slice(&assets.manifest).unwrap();
    assert_eq!(manifest["abi_version"], 19);
}

#[test]
fn declarative_hierarchy_emphasis_and_facts_are_reusable_safe_components() {
    let mut c = config();
    let document = Document {
        title: "Record viewer".into(),
        subtitle: "Independent presentation consumer".into(),
        children: vec![
            component!(heading "record-title", "Record <one>"),
            component!(caption "record-hint", "Bounded metadata"),
            component!(context "record-context", "collection / record"),
            component!(primary "record-load", "Load", "load_record"),
            component!(facts "record-facts"),
        ],
    };
    c.document = document.clone();
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("<h3 id=\"record-title\""));
    assert!(html.contains("Record &lt;one&gt;"));
    assert!(html.contains("class=\"fg-caption\""));
    assert!(html.contains("class=\"fg-context\""));
    assert!(html.contains("class=\"fg-button fg-button-primary\""));
    assert!(html.contains("class=\"fg-details fg-facts\""));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
    let mut c = config();
    c.document = document;
    c.document.children.push(component!(facts "record-title"));
    assert!(register_assets("assets", c).is_err());
    let css = std::str::from_utf8(&assets.files["style.css"]).unwrap();
    assert!(!css.contains("p:first-child"));
    assert!(css.contains("[data-tone=warning]"));
}

#[test]
fn source_shape_uses_declarative_primitives_and_report_local_actions() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    for id in [
        "source-shape-panel",
        "source-shape-summary",
        "source-shape-details",
        "source-shape",
        "shape-previous",
        "shape-more",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "missing {id}");
    }
    assert!(html.contains("previous_shape"));
    assert!(html.contains("more_shape"));
    assert!(html.contains("not a complexity score"));
    assert!(html.contains("not resolved implementations"));
    for name in ["main.js", "worker.js"] {
        let js = std::str::from_utf8(&assets.files[name]).unwrap();
        assert!(!js.contains("Cargo.toml"));
        assert!(!js.contains("candidate_structs"));
    }
}

#[test]
fn repeated_row_actions_preserve_distinct_stable_focus_identity() {
    let assets = build(config());
    let main = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    assert!(main.contains("b.id+':'+key+':select:'+JSON.stringify(row.action)"));
    assert!(main.contains("b.id+':'+key+':toggle:'+JSON.stringify(row.toggle)"));
}
