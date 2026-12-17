use openui_core::{
    diagnostic::MAX_EXPANDED_BYTES, Diagnostic, ErrorCode, KernelHost, Runtime, StreamingParser,
    UiNode, Value,
};

#[derive(Default)]
struct Host(usize);

impl KernelHost for Host {
    fn query(&mut self, name: &str, _: &Value) -> Option<Value> {
        self.0 += 1;
        match name {
            "live" => Some(Value::Str("server".into())),
            "sys.mem" => Some(Value::object_from(vec![("used_kb", Value::Num(42.))])),
            "null" => Some(Value::Null),
            _ => None,
        }
    }

    fn syscall(&mut self, _: &str, _: &Value) -> Value {
        panic!("value functions must not run a syscall")
    }
}

fn render(source: &str) -> Result<UiNode, Diagnostic> {
    let mut parser = StreamingParser::new();
    parser.push_chunk(source)?;
    parser.finish()?;
    Ok(Runtime::new()
        .evaluate(&parser.program, &mut Host::default())?
        .root
        .unwrap())
}

#[test]
fn pure_calls_in_props_references_and_fallbacks() {
    let root = render(
        r#"name = "Straße"
label = @Upper(name)
root = Column([
  Text(label),
  Text(@Lower("ÅBC")),
  Text(@Len("aé")),
  Text(@Len([1,2,3])),
  Text(@Round(-1.5)),
  Text(@Round(1.234, 2)),
  Text(@Join(["a",@Upper("b")], " / ")),
  Text(@Contains("abc", "bc")),
  Text(@Contains([1,2], "2")),
  Text(Query("offline", {}, @Lower(label))),
  Text(Query("live", {}, @Upper(42))),
  Progress("count", @Len([1,2]), 4),
  Sparkline(@Round([1.25, -1.25], 1))
])"#,
    )
    .unwrap();
    let children = root.children_arg(0);
    let values: Vec<_> = children[..11].iter().map(|c| c.display_arg(0)).collect();
    assert_eq!(
        values,
        ["STRASSE", "åbc", "2", "3", "-2", "1.23", "a / B", "true", "false", "strasse", "server"]
    );
    assert_eq!(children[11].num_arg(1), Some(2.));
    assert_eq!(
        children[12].args[0],
        openui_core::eval::UiProp::Val(Value::Array(vec![Value::Num(1.3), Value::Num(-1.3)]))
    );
}

#[test]
fn invalid_calls_report_statement_byte_offsets() {
    use ErrorCode::*;
    let prefix = "# café\n   ";
    for (expr, code) in [
        ("StatCard(1)", UnknownComponent),
        ("Progress(1, 2)", WrongArity),
        ("FormControl(\"only a label\")", WrongArity),
        ("Window(\"title\", 320, null, [])", WrongArity),
        ("Divider(1)", WrongArity),
        ("Text(@Upper())", WrongArity),
        ("Text(@Len(1,2))", WrongArity),
        ("Text(@Join([]))", WrongArity),
        ("Text(@Contains([]))", WrongArity),
        ("Text(@Round(1,1,1))", WrongArity),
        ("Text(@Lower(1))", UnexpectedToken),
        ("Text(@Upper([1]))", UnexpectedToken),
        ("Text(@Len(false))", UnexpectedToken),
        ("Text(@Round(\"1\"))", UnexpectedToken),
        ("Text(@Round(1,0.5))", UnexpectedToken),
        ("Text(@Join([1],\",\"))", UnexpectedToken),
        ("Text(@Contains(1,2))", UnexpectedToken),
        ("Text([1,2])", UnexpectedToken),
        ("Progress(\"p\", Query(\"live\"), 100)", UnexpectedToken),
        ("Window(\"title\", \"320\", 200, [])", UnexpectedToken),
        ("Slider(\"x\", 0, 5, \"3\")", UnexpectedToken),
        ("Sparkline([1, \"2\"])", UnexpectedToken),
        ("BarChart([\"x\"], [false])", UnexpectedToken),
        ("Button(\"go\", @Upper(\"oops\"))", UnexpectedToken),
        ("Button(\"go\", Action([@Lower(\"x\")]))", UnexpectedToken),
        ("Text(@CloseWindow())", UnexpectedToken),
        ("Row([Text(1),42])", UnexpectedToken),
    ] {
        let err = render(&format!("{prefix}root = {expr}")).unwrap_err();
        assert_eq!((err.code, err.offset), (code, prefix.len()), "{expr}");
    }
}

#[test]
fn referenced_failure_keeps_its_own_offset() {
    for prefix in ["", "# π\n"] {
        let err = render(&format!(
            "{prefix}bad = @Len(3)\nlabel = Text(bad)\nroot = Row([label])"
        ))
        .unwrap_err();
        assert_eq!(
            (err.code, err.offset),
            (ErrorCode::UnexpectedToken, prefix.len())
        );
    }
}

#[test]
fn repeated_separator_and_unicode_expansion_are_bounded_before_publication() {
    let source = format!(
        "sep = \"{}\"\nroot = Text(@Join([{}], sep))",
        "x".repeat(4096),
        "\"\",".repeat(40)
    );
    let err = render(&source).unwrap_err();
    assert_eq!(err.code, ErrorCode::BudgetExceeded);
    assert_eq!(err.offset, source.find("root").unwrap());
    let mut parser = StreamingParser::new();
    parser.push_chunk("root = Text(@Lower($big))").unwrap();
    parser.finish().unwrap();
    let mut runtime = Runtime::new();
    // Each two-byte I-with-dot becomes a three-byte i and combining dot.
    runtime.set_var("big", Value::Str("İ".repeat(MAX_EXPANDED_BYTES / 4)));
    let err = runtime
        .evaluate(&parser.program, &mut Host::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::BudgetExceeded);
}

#[test]
fn streamed_forward_reference_and_reactive_action() {
    let mut parser = StreamingParser::new();
    let mut runtime = Runtime::new();
    let mut host = Host::default();
    let source = r#"root = Column([Text(@Upper($name)), action])
$name = @Lower(initial)
initial = "AB"
action = Button("Add", @Set($name, @Join([$name, "c"], "")))
"#;
    for chunk in source.as_bytes().chunks(13) {
        parser
            .push_chunk(std::str::from_utf8(chunk).unwrap())
            .unwrap();
        runtime.evaluate(&parser.program, &mut host).unwrap();
    }
    parser.finish().unwrap();
    let before = runtime
        .evaluate(&parser.program, &mut host)
        .unwrap()
        .root
        .unwrap();
    assert_eq!(before.children_arg(0)[0].display_arg(0), "AB");
    runtime
        .run_actions(
            before.children_arg(0)[1].action_arg(1).unwrap(),
            &parser.program,
            &mut host,
        )
        .unwrap();
    let after = runtime
        .evaluate(&parser.program, &mut host)
        .unwrap()
        .root
        .unwrap();
    assert_eq!(after.children_arg(0)[0].display_arg(0), "ABC");
    assert_eq!(host.0, 0);
}

#[test]
fn named_query_checks_functions_and_interval_before_dispatch() {
    let mut parser = StreamingParser::new();
    parser
        .push_chunk(
            r#"root = Text(q)
q = Query(@Lower("LIVE"), {}, @Upper("waiting"), @Round(2.2))"#,
        )
        .unwrap();
    parser.finish().unwrap();
    let mut rt = Runtime::new();
    let mut host = Host::default();
    let p = &parser.program;
    let view = rt.evaluate(p, &mut host).unwrap().root.unwrap();
    assert_eq!(view.display_arg(0), "WAITING");
    rt.poll_tools(p, &mut host, 0).unwrap();
    rt.poll_tools(p, &mut host, 1).unwrap();
    let view = rt.evaluate(p, &mut host).unwrap().root.unwrap();
    assert_eq!(view.display_arg(0), "server");
    assert_eq!(host.0, 1);

    for args in [r#"1, {}, 0"#, r#""live", {}, 0, "two""#] {
        let mut parser = StreamingParser::new();
        parser
            .push_chunk(&format!("root = Text(q)\nq = Query({args})"))
            .unwrap();
        parser.finish().unwrap();
        let err = Runtime::new()
            .poll_tools(&parser.program, &mut host, 0)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::UnexpectedToken);
        assert_eq!(err.offset, parser.program.find("q").unwrap().offset);
        assert_eq!(host.0, 1);
    }
}

#[test]
fn validated_write_waits_for_successful_completed_evaluation() {
    let mut parser = StreamingParser::new();
    parser
        .push_chunk(
            "root = Text(@Upper($title))\nsave = FsWrite(\"/note\", @Lower(\"OK\"))\n$title = 3\n",
        )
        .unwrap();
    parser.finish().unwrap();
    let mut rt = Runtime::new();
    let mut host = Host::default();
    let p = &parser.program;
    assert_eq!(
        rt.evaluate(p, &mut host).unwrap_err().code,
        ErrorCode::UnexpectedToken
    );
    rt.set_var("title", Value::Str("valid".into()));
    rt.set_streaming(true);
    assert!(rt.evaluate(p, &mut host).unwrap().new_mutations.is_empty());
    rt.set_streaming(false);
    assert_eq!(rt.evaluate(p, &mut host).unwrap().new_mutations.len(), 1);
}

#[test]
fn forward_defaults_are_independent_of_interim_evaluation() {
    let source = "$label = @Upper($name)\n$name = \"ok\"\nroot = Text($label)\n";
    for interim in [true, false] {
        let mut parser = StreamingParser::new();
        let mut rt = Runtime::new();
        let mut host = Host::default();
        parser.push_chunk(source).unwrap();
        if interim {
            rt.evaluate(&parser.program, &mut host).unwrap();
        }
        parser.finish().unwrap();
        let view = rt
            .evaluate(&parser.program, &mut host)
            .unwrap()
            .root
            .unwrap();
        assert_eq!(view.display_arg(0), "OK");
    }
    let mut parser = StreamingParser::new();
    parser.push_chunk(source).unwrap();
    parser.finish().unwrap();
    let mut rt = Runtime::new();
    rt.set_var("name", Value::Str("edited".into()));
    rt.evaluate(&parser.program, &mut Host::default()).unwrap();
    assert_eq!(rt.get_var("label"), Value::Str("EDITED".into()));
    assert_eq!(rt.get_var("name"), Value::Str("edited".into()));

    let cycle = render("$a = $b\n$b = $a\nroot = Text($a)").unwrap_err();
    assert_eq!(cycle.code, ErrorCode::BudgetExceeded);
}

#[test]
fn named_query_defers_required_prop_until_loaded() {
    for name in ["sys.mem", "live", "null"] {
        let mut parser = StreamingParser::new();
        let mut rt = Runtime::new();
        let mut host = Host::default();
        parser
            .push_chunk(&format!(
                "q = Query(\"{name}\")\nroot = Progress(\"Memory\", q.used_kb, 100)\n"
            ))
            .unwrap();
        assert!(rt
            .evaluate(&parser.program, &mut host)
            .unwrap()
            .root
            .is_some());
        parser.finish().unwrap();
        let p = &parser.program;
        for tick in 0..2 {
            assert!(rt.evaluate(p, &mut host).unwrap().root.is_some());
            rt.poll_tools(p, &mut host, tick).unwrap();
        }
        let loaded = rt.evaluate(p, &mut host);
        if name == "sys.mem" {
            assert_eq!(loaded.unwrap().root.unwrap().num_arg(1), Some(42.));
        } else {
            assert_eq!(loaded.unwrap_err().code, ErrorCode::UnexpectedToken);
        }
        assert_eq!(host.0, 1);
    }
}

#[test]
fn computed_interval_waits_for_its_query_without_evaluating_fallback() {
    let mut parser = StreamingParser::new();
    parser.push_chunk(
        "a = Query(\"live\", {}, @Upper(42), @Round(z.used_kb))\nz = Query(\"sys.mem\")\nroot = Text(1)"
    ).unwrap();
    parser.finish().unwrap();
    let mut rt = Runtime::new();
    let mut host = Host::default();
    use openui_core::tools::Status;
    rt.poll_tools(&parser.program, &mut host, 0).unwrap();
    assert_eq!(rt.tool_state("a").unwrap().status, Status::Idle);
    assert_eq!(rt.tool_state("z").unwrap().status, Status::Loading);
    rt.poll_tools(&parser.program, &mut host, 1).unwrap();
    assert_eq!(rt.tool_state("a").unwrap().status, Status::Loading);
    rt.poll_tools(&parser.program, &mut host, 2).unwrap();
    assert_eq!(
        rt.tool_state("a").unwrap().data,
        Some(Value::Str("server".into()))
    );
    assert_eq!(host.0, 2);
}

#[test]
fn pending_ternaries_wait_in_both_value_and_child_positions() {
    for expr in [
        "Text(flag ? \"ready\" : @Upper(42))",
        "flag ? Text(\"ready\") : Text(@Upper(42))",
    ] {
        let mut parser = StreamingParser::new();
        let mut rt = Runtime::new();
        let mut host = Host::default();
        parser
            .push_chunk(&format!("root = Row([{expr}])\n"))
            .unwrap();
        rt.evaluate(&parser.program, &mut host).unwrap();
        parser.push_chunk("flag = true\n").unwrap();
        parser.finish().unwrap();
        let view = rt
            .evaluate(&parser.program, &mut host)
            .unwrap()
            .root
            .unwrap();
        assert_eq!(view.children_arg(0)[0].display_arg(0), "ready");
        assert_eq!(
            render(&format!("flag = false\nroot = Row([{expr}])"))
                .unwrap_err()
                .code,
            ErrorCode::UnexpectedToken
        );
    }
}

#[test]
fn conditional_null_children_leave_their_siblings_visible() {
    let root = render(
        r#"root = Window("Conditional", 400, 200, [false ? Text("hidden") : null, Text("kept")])"#,
    )
    .unwrap();
    assert_eq!(root.children_arg(3).len(), 1);
    assert_eq!(root.children_arg(3)[0].display_arg(0), "kept");
}

#[test]
fn patch_accepts_effects_but_rejects_scalar_children() {
    let view =
        render("op = FsWrite(\"file\", \"text\")\nroot = KernelPatch([op, Text(\"ok\")])").unwrap();
    assert_eq!(view.display_arg(0), "ok");
    assert_eq!(
        render("root = KernelPatch([Text(\"ok\"), 42])")
            .unwrap_err()
            .code,
        ErrorCode::UnexpectedToken
    );
}

#[test]
fn optional_child_distinguishes_null_from_a_scalar() {
    render(r#"root = Form("id", Input("text"), null)"#).unwrap();
    assert_eq!(
        render(r#"root = Form("id", Input("text"), 42)"#)
            .unwrap_err()
            .code,
        ErrorCode::UnexpectedToken
    );
}

#[test]
fn round_preserves_exact_integers() {
    let view = render("root = Text(@Round(2251799813685199, 1) == 2251799813685199)").unwrap();
    assert_eq!(view.bool_arg(0), Some(true));
}

fn completed(source: &str) -> openui_core::Program {
    let mut parser = StreamingParser::new();
    parser.push_chunk(source).unwrap();
    parser.finish().unwrap();
    parser.program
}

#[test]
fn patch_checks_single_item_before_window_fallback() {
    let p = completed("other = Window(\"Unrelated\", 400, 200, [])\nroot = KernelPatch(42)");
    let err = Runtime::new()
        .evaluate(&p, &mut Host::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::UnexpectedToken);
    assert_eq!(err.offset, p.find("root").unwrap().offset);
    assert_eq!(
        render("root = KernelPatch(Text(\"ok\"))")
            .unwrap()
            .display_arg(0),
        "ok"
    );
}

#[test]
fn pending_actions_are_unavailable_and_rechecked_on_click() {
    let p = completed(
        r#"$x = "keep"
q = Query("live")
byName = Mutation(@Lower(q), {})
byArgs = Mutation("store", {v: q})
root = Row([Button("Copy", @Set($x, @Upper(q))),
            Button("Name", @Run(byName)),
            Button("Args", Action([@Run(byArgs), @Set($x, "ran")]))])"#,
    );
    let mut h = Host::default();
    let mut rt = Runtime::new();
    let pending = rt.evaluate(&p, &mut h).unwrap().root.unwrap();
    assert!(pending
        .children_arg(0)
        .iter()
        .all(|b| b.action_arg(1).is_none()));
    for tick in 0..2 {
        rt.poll_tools(&p, &mut h, tick).unwrap();
    }
    let ready = rt.evaluate(&p, &mut h).unwrap().root.unwrap();
    let buttons = ready.children_arg(0);
    rt.run_actions(buttons[0].action_arg(1).unwrap(), &p, &mut h)
        .unwrap();
    assert_eq!(rt.get_var("x"), Value::Str("SERVER".into()));

    // Old hit targets can outlive a snapshot. Do not write, schedule or
    // continue the rest of an action list with unresolved inputs.
    rt.reset();
    rt.evaluate(&p, &mut h).unwrap();
    for button in buttons {
        rt.run_actions(button.action_arg(1).unwrap(), &p, &mut h)
            .unwrap();
        assert_eq!(rt.get_var("x"), Value::Str("keep".into()));
    }
    rt.poll_tools(&p, &mut h, 2).unwrap(); // Host panics on any mutation.
    assert_eq!(h.0, 1);
}

#[test]
fn round_distinguishes_below_midpoint_from_exact_tie() {
    let view = render("root = Sparkline(@Round([0.44999999999999996, -0.44999999999999996, 0.45, 1.25, -1.25], 1))").unwrap();
    assert_eq!(
        view.args[0],
        openui_core::eval::UiProp::Val(Value::Array(
            [0.4, -0.4, 0.5, 1.3, -1.3]
                .into_iter()
                .map(Value::Num)
                .collect()
        ))
    );
}

#[test]
fn only_selected_interval_dependencies_block_polling() {
    use openui_core::tools::Status;
    let p = completed(
        r#"a = Query("live", {}, null, $live ? z.used_kb : 1)
z = Query("missing", {}, {used_kb: 5})
root = Text("ok")"#,
    );
    let mut h = Host::default();
    let mut rt = Runtime::new();
    rt.set_var("live", Value::Bool(true));
    for tick in 0..2 {
        rt.poll_tools(&p, &mut h, tick).unwrap();
    }
    assert_eq!(rt.tool_state("z").unwrap().status, Status::Error);
    assert_eq!(rt.tool_state("a").unwrap().status, Status::Idle);
    rt.set_var("live", Value::Bool(false));
    for tick in 2..4 {
        rt.poll_tools(&p, &mut h, tick).unwrap();
    }
    assert_eq!(rt.tool_state("a").unwrap().status, Status::Success);
    assert_eq!(h.0, 2);
}

#[test]
fn null_fallback_waits_but_a_null_snapshot_is_checked() {
    for name in ["sys.mem", "null"] {
        let p = completed(&format!(
            "q = Query(\"{name}\", {{}}, null, 1)\nroot = Progress(\"Memory\", q.used_kb, 100)"
        ));
        let mut rt = Runtime::new();
        let mut h = Host::default();
        for tick in 0..2 {
            assert!(rt.evaluate(&p, &mut h).unwrap().root.is_some());
            rt.poll_tools(&p, &mut h, tick).unwrap();
        }
        let loaded = rt.evaluate(&p, &mut h);
        if name == "null" {
            assert_eq!(loaded.unwrap_err().code, ErrorCode::UnexpectedToken);
        } else {
            assert_eq!(loaded.unwrap().root.unwrap().num_arg(1), Some(42.));
        }
    }
}

#[test]
fn poll_waits_for_pending_inputs_but_accepts_null_parameters() {
    use openui_core::tools::Status;
    for args in [
        r#""live", {v: $filter}"#,
        r#"@Lower($filter), null"#,
        r#""live", null, null, @Len($filter)"#,
    ] {
        let p = completed(&format!(
            "a = Query({args})\n$filter = @Upper(z)\nz = Query(\"live\")\nroot = Text(\"ok\")"
        ));
        let mut rt = Runtime::new();
        let mut h = Host::default();
        rt.evaluate(&p, &mut h).unwrap();
        for tick in 0..2 {
            rt.poll_tools(&p, &mut h, tick).unwrap();
            assert_eq!(rt.tool_state("a").unwrap().status, Status::Idle);
        }
        assert_eq!(h.0, 1);
        rt.evaluate(&p, &mut h).unwrap();
        for tick in 2..4 {
            rt.poll_tools(&p, &mut h, tick).unwrap();
        }
        assert_eq!(h.0, 2);
    }
}

#[test]
fn action_readiness_stages_local_writes_in_order() {
    let p = completed(
        r#"$useRemote = true
q = Query("missing")
m = Mutation("store", $useRemote ? q : {})
root = Row([Button("Save local", Action([@Set($useRemote, false), @Run(m)])),
            Button("Remote", @Run(m)),
            Button("Reset", Action([@Set($useRemote, false), @Reset($useRemote), @Run(m)]))])"#,
    );
    let mut rt = Runtime::new();
    let mut h = Host::default();
    let view = rt.evaluate(&p, &mut h).unwrap().root.unwrap();
    let buttons = view.children_arg(0);
    let steps = buttons[0].action_arg(1).expect("local branch is ready");
    assert!(buttons[1].action_arg(1).is_none());
    assert!(buttons[2].action_arg(1).is_none());
    assert_eq!(rt.get_var("useRemote"), Value::Bool(true));
    assert_eq!(h.0, 0);
    assert!(rt.tool_state("m").is_none());
    rt.run_actions(steps, &p, &mut h).unwrap();
    assert_eq!(rt.get_var("useRemote"), Value::Bool(false));
    assert_eq!(
        rt.tool_state("m").unwrap().status,
        openui_core::tools::Status::Loading
    );
}

#[test]
fn set_needs_only_the_rhs_when_the_default_is_pending() {
    let p = completed(
        r#"$x = @Upper(q)
q = Query("missing")
root = Row([Button("Use local", @Set($x, "manual")), Button("Wait", @Set($x, @Upper(q)))])"#,
    );
    let mut rt = Runtime::new();
    let mut h = Host::default();
    let view = rt.evaluate(&p, &mut h).unwrap().root.unwrap();
    let buttons = view.children_arg(0);
    assert!(buttons[1].action_arg(1).is_none());
    rt.run_actions(buttons[0].action_arg(1).unwrap(), &p, &mut h)
        .unwrap();
    rt.evaluate(&p, &mut h).unwrap();
    assert_eq!(rt.get_var("x"), Value::Str("manual".into()));
}

#[test]
fn round_preserves_fractional_inputs_beyond_binary_precision() {
    let view =
        render("root = Sparkline(@Round([259480.578, -259480.578, 0.0000000000000016], 15))")
            .unwrap();
    assert_eq!(
        view.args[0],
        openui_core::eval::UiProp::Val(Value::Array(
            [259480.578, -259480.578, 0.000000000000002]
                .into_iter()
                .map(Value::Num)
                .collect()
        ))
    );
}

#[test]
fn evaluated_null_fallback_waits_for_a_snapshot() {
    for name in ["sys.mem", "null"] {
        let p = completed(&format!(
            r#"fallback = null
q = Query("{name}", {{}}, fallback, 1)
root = Progress("Memory", q.used_kb, 100)"#
        ));
        let mut rt = Runtime::new();
        let mut h = Host::default();
        for tick in 0..2 {
            assert!(rt.evaluate(&p, &mut h).unwrap().root.is_some());
            rt.poll_tools(&p, &mut h, tick).unwrap();
        }
        let view = rt.evaluate(&p, &mut h);
        if name == "null" {
            assert_eq!(view.unwrap_err().code, ErrorCode::UnexpectedToken);
        } else {
            assert_eq!(view.unwrap().root.unwrap().num_arg(1), Some(42.));
        }
    }
    let mut h = Host::default();
    let p = completed(
        r#"q = Query("missing", {}, Query("live"))
root = Text(q)"#,
    );
    let view = Runtime::new().evaluate(&p, &mut h).unwrap().root.unwrap();
    assert_eq!(view.display_arg(0), "server");
    assert_eq!(h.0, 1);
}

#[test]
fn staged_action_reads_cannot_bypass_the_expansion_budget() {
    let steps = ["@Set($x, $x + $x)"; 18].join(", ");
    let err = render(&format!(
        "$x = \"A\"\nroot = Button(\"Grow\", Action([{steps}]))"
    ))
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BudgetExceeded);
}
