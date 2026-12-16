use openui_core::apps::{AppCommand, AppRegistry, LinkEvent, LinkTracker, MAX_LINK_EVENTS, MIXER_ID, WATCH_ID};
use openui_core::themes::{ThemeDefinition, ThemeHistory};
use openui_core::system_change::SystemChange;
use openui_core::widgets::{WidgetCommand, WidgetRegistry};
use openui_core::{HostCall, KernelHost, KernelMutation, KuiVm, Runtime, StreamingParser, Value};

struct MockHost {
    syscalls: Vec<(String, Value)>,
    used_kb: f64,
}

#[test]
fn system_change_accepts_only_one_supported_proposal() {
    assert_eq!(SystemChange::parse(r#"root = SystemChange("timer", 250)"#).unwrap(), SystemChange::Timer(250));
    assert_eq!(SystemChange::parse(r#"root = SystemChange("cable", false)"#).unwrap(), SystemChange::Cable(false));
    assert!(SystemChange::parse(r#"root = SystemChange("timer", 1000)"#).is_err());
    assert!(SystemChange::parse("root = SystemChange(\"cable\", true)\nother = Window(\"test\")").is_err());
    assert!(SystemChange::parse(r#"root = SystemChange("write-msr", 0)"#).is_err());
}

#[test]
fn stopwatch_layout_keeps_native_actions_and_rejects_generated_actions() {
    let layout = AppCommand::parse(r#"root = DesktopApp("stopwatch", 0, Stopwatch("Clock", "Time elapsed", "Go", "Hold", "Clear"))"#).unwrap();
    let source = layout.layout().window_source();
    assert!(source.contains(r#"Button("Hold", @NativeStopwatch(2))"#));
    assert!(!layout.layout().recovers_stopwatch());
    assert!(AppCommand::parse(r#"root = DesktopApp("stopwatch", 0, Stopwatch("Clock", "Elapsed", @Syscall("proc.spawn", {}), "Pause", "Reset"))"#).is_err());
}

#[test]
fn desktop_rules_survive_a_snapshot_and_reject_invalid_arguments() {
    let stopwatch = r#"root = DesktopApp("stopwatch", 0, Stopwatch("Process Rescue", "Elapsed", "Start", "Pause", "Reset", true))"#;
    let watch = r###"root = DesktopApp("network-watch", 0, NetworkWatch("Offline Desk", true, DesktopTheme("Offline Desk", "#381D27", "#382D36", "#962D40", "#FFF1E4")))"###;

    let mut apps = AppRegistry::default();
    apps.apply(AppCommand::parse(stopwatch).unwrap()).unwrap();
    apps.apply(AppCommand::parse(watch).unwrap()).unwrap();
    let apps = AppRegistry::decode_snapshot(&apps.encode_snapshot()).unwrap();
    let clock = apps.get("stopwatch").unwrap().layout();
    assert!(clock.recovers_stopwatch());
    assert!(clock.window_source().contains("@TestStopwatchFault()"));
    let watch_layout = apps.get(WATCH_ID).unwrap().layout();
    assert_eq!(watch_layout.offline_theme().unwrap().name, "Offline Desk");

    let bad_clock = stopwatch.replace("true", "1");
    let bad_watch = watch.replace("\"#FFF1E4\"", "\"#000000\"");
    assert!(AppCommand::parse(&bad_clock).is_err());
    assert!(AppCommand::parse(&bad_watch).is_err());
}

#[test]
fn linux_text_panel_restores_only_the_approved_commands() {
    let source = r#"root = DesktopApp("linux-tool", 0, LinuxTool("My Filters", [Tool("Reverse", "reverse"), Tool("Word count", "words")]))"#;
    let mut apps = AppRegistry::default();
    apps.apply(AppCommand::parse(source).unwrap()).unwrap();
    let saved = AppRegistry::decode_snapshot(&apps.encode_snapshot()).unwrap();
    let panel = saved.get("linux-tool").unwrap().layout().window_source();
    assert!(panel.contains(r#"TextField("Standard input", $input)"#));
    assert!(panel.contains(r#"@RunLinuxText("reverse", $input)"#));
    assert!(panel.contains(r#"@RunLinuxText("words", $input)"#));
    assert!(!panel.contains(r#"@RunLinuxText("uppercase", $input)"#));
    assert!(AppCommand::parse(&source.replace(r#""words""#, r#""arbitrary""#)).is_err());
    assert!(AppCommand::parse(&source.replace(r#""words""#, r#""reverse""#)).is_err());
}

#[test]
fn desktop_app_keeps_settings_when_revised_rebooted_and_undone() {
    let install = r#"root = DesktopApp("room-mixer", 0, Mixer("Room Mixer", [Fader("level", "Output Level", 0, 100, 25)]))"#;
    let update = r#"root = DesktopApp("room-mixer", 1, Mixer("Room Mixer", [Fader("level", "Output Level", 0, 100, 25), Fader("balance", "Balance", -100, 100, 0), Fader("test", "Test", -100, 100, -20)]))"#;
    let mut apps = AppRegistry::default();
    assert_eq!(apps.apply(AppCommand::parse(install).unwrap()).unwrap(), 1);
    apps.set_settings(MIXER_ID, &[("level".into(), 67.5)]).unwrap();
    assert_eq!(apps.get(MIXER_ID).unwrap().revision, 1);
    assert!(apps.apply(AppCommand::parse(install).unwrap()).is_err());
    assert!(AppCommand::parse(&format!("{update}\nextra = Window(\"Extra\")")).is_err());
    apps.apply(AppCommand::parse(update).unwrap()).unwrap();

    let mut apps = AppRegistry::decode_snapshot(&apps.encode_snapshot()).unwrap();
    let mixer = apps.get(MIXER_ID).unwrap();
    assert_eq!(mixer.setting_by_key("level"), Some(67.5));
    assert_eq!(mixer.setting_by_key("balance"), Some(0.0));
    assert_eq!(mixer.setting_by_key("test"), Some(-20.0));
    apps.undo(MIXER_ID).unwrap();
    let mixer = apps.get(MIXER_ID).unwrap();
    assert_eq!(mixer.setting_by_key("level"), Some(67.5));
    assert_eq!(mixer.setting_by_key("balance"), None);
}

#[test]
fn network_watch_logs_debounced_transitions_and_keeps_the_last_ten() {
    let mut tracker = LinkTracker::default();
    assert_eq!(tracker.observe(Some(true), 1), None);
    assert_eq!(tracker.observe(Some(true), 1), None);
    assert_eq!(tracker.status(), Some(true));
    assert_eq!(tracker.observe(Some(false), 2), None);
    assert_eq!(tracker.observe(Some(true), 2), None);
    assert_eq!(tracker.observe(Some(false), 3), None);
    assert_eq!(tracker.observe(Some(false), 3), Some((false, None)));
    assert_eq!(tracker.observe(Some(true), 14), None);
    assert_eq!(tracker.observe(Some(true), 14), Some((true, Some(11))));

    let mut apps = AppRegistry::default();
    apps.apply(AppCommand::parse(r#"root = DesktopApp("network-watch", 0, NetworkWatch("Network Watch", false))"#).unwrap()).unwrap();
    for index in 0..(MAX_LINK_EVENTS + 2) {
        apps.record(LinkEvent {
            time: format!("2026-12-11 12:00:{index:02}"),
            up: index % 2 == 1,
            downtime_seconds: (index % 2 == 1).then_some(11),
        }).unwrap();
    }
    apps.apply(AppCommand::parse(r#"root = DesktopApp("network-watch", 1, NetworkWatch("Network Watch", true))"#).unwrap()).unwrap();
    let mut apps = AppRegistry::decode_snapshot(&apps.encode_snapshot()).unwrap();
    assert_eq!(apps.events().len(), MAX_LINK_EVENTS);
    assert_eq!(apps.events().first().unwrap().time, "2026-12-11 12:00:02");
    assert_eq!(apps.events().last().unwrap().downtime_seconds, Some(11));
    apps.undo(WATCH_ID).unwrap();
    assert_eq!(apps.events().len(), MAX_LINK_EVENTS);
    apps.remove(WATCH_ID).unwrap();
    assert!(apps.events().is_empty());
}

impl KernelHost for MockHost {
    fn query(&mut self, name: &str, _args: &Value) -> Option<Value> {
        match name {
            "sys.mem" => Some(Value::object_from(vec![
                ("used_kb", Value::Num(self.used_kb)),
                ("total_kb", Value::Num(32768.0)),
            ])),
            _ => None,
        }
    }

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        self.syscalls.push((name.to_string(), args.clone()));
        Value::Bool(true)
    }
}

struct MockVmHost {
    pixels: usize,
    beeps: Vec<(u32, u32)>,
}

impl HostCall for MockVmHost {
    fn set_pixel(&mut self, _x: i32, _y: i32, _color: u32) {
        self.pixels += 1;
    }
    fn fill_rect(&mut self, _x: i32, _y: i32, _w: i32, _h: i32, _color: u32) {
        self.pixels += 10;
    }
    fn clear(&mut self, _color: u32) {}
    fn beep(&mut self, hz: u32, ms: u32) {
        self.beeps.push((hz, ms));
    }
    fn ticks(&self) -> u32 {
        42
    }
}

#[test]
fn streaming_kernel_patch_and_reactive_state() {
    let script = r#"
```openui
root = KernelPatch([drv, win], "Installed PC-Speaker Synth")
drv = HardwareDriver("pcspeaker", {port: 0x61})
$bpm = 120
mem = Query("sys.mem", {}, {used_kb: 0, total_kb: 1})
win = Window("Ring-0 Synth", 520, 340, [hdr, stat, btn])
hdr = Header("Synth BPM: " + $bpm, "Heap " + mem.used_kb + " KB")
stat = Stat("BPM", $bpm)
btn = Button("Boost", Action([@Set($bpm, 180), @Syscall("pcspeaker.tone", {hz: 440, ms: 100})]), "primary")
```
"#;

    let mut parser = StreamingParser::new();
    let mut rt = Runtime::new();
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 4096.0,
    };
    let mut mutations = vec![];

    // Feed character-by-character chunks to verify live streaming!
    for chunk in script.as_bytes().chunks(13) {
        let s = std::str::from_utf8(chunk).unwrap();
        parser.push_chunk(s).unwrap();
        let res = rt.evaluate(&parser.program, &mut host).unwrap();
        mutations.extend(res.new_mutations);
    }
    parser.finish().unwrap();
    rt.poll_tools(&parser.program, &mut host, 0).unwrap();
    rt.poll_tools(&parser.program, &mut host, 1).unwrap();
    let res = rt.evaluate(&parser.program, &mut host).unwrap();
    mutations.extend(res.new_mutations);

    assert_eq!(res.summary.as_deref(), Some("Installed PC-Speaker Synth"));
    assert_eq!(mutations.len(), 1);
    assert!(matches!(
        &mutations[0],
        KernelMutation::HardwareDriver { device, .. } if device == "pcspeaker"
    ));

    let win = res.root.expect("expected root Window");
    assert_eq!(win.kind, "Window");
    assert_eq!(win.str_arg(0), Some("Ring-0 Synth"));
    let children = win.children_arg(3);
    assert_eq!(children.len(), 3);
    assert_eq!(children[0].display_arg(0), "Synth BPM: 120");
    assert_eq!(children[0].display_arg(1), "Heap 4096 KB");

    // Click button -> runs @Set + @Syscall locally without LLM!
    let actions = children[2].action_arg(1).expect("button action");
    rt.run_actions(actions, &parser.program, &mut host).unwrap();
    assert_eq!(rt.get_var("bpm"), Value::Num(180.0));
    assert_eq!(host.syscalls.len(), 1);
    assert_eq!(host.syscalls[0].0, "pcspeaker.tone");

    let res2 = rt.evaluate(&parser.program, &mut host).unwrap();
    let win2 = res2.root.unwrap();
    assert_eq!(win2.children_arg(3)[0].display_arg(0), "Synth BPM: 180");
}

#[test]
fn kui_vm_compiles_and_runs_sandboxed_module() {
    let code = r#"
        y = 0;
        while (y < 4) {
            x = 0;
            while (x < 4) {
                c = hsv((x * 30 + y * 30 + t * 5) % 360, 240, 255);
                px(x, y, c);
                x = x + 1;
            }
            y = y + 1;
        }
        beep(440 + t, 80);
        mem[0] = mem[0] + 1;
        return mem[0];
    "#;

    let mut vm = KuiVm::compile(code).expect("compile ok");
    let mut host = MockVmHost {
        pixels: 0,
        beeps: vec![],
    };
    let r1 = vm.run(&[("t", 10)], &mut host, 50_000).expect("run 1");
    let r2 = vm.run(&[("t", 20)], &mut host, 50_000).expect("run 2");
    assert_eq!(r1, 1);
    assert_eq!(r2, 2);
    assert_eq!(host.pixels, 32);
    assert_eq!(host.beeps, vec![(450, 80), (460, 80)]);
}

#[test]
fn taskbar_widget_can_be_sampled_updated_and_undone() {
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 4096.0,
    };
    let mut widgets = WidgetRegistry::default();
    let source = r#"root = TaskbarWidget("activity", 0, "Memory", mem.used_kb + " KB")
mem = Query("sys.mem", {}, {used_kb: 0})"#;
    let command = WidgetCommand::parse(source).unwrap();
    assert_eq!(command.preview(&mut host).unwrap(), "Memory: 4096 KB");
    assert!(widgets.entries().is_empty());
    widgets.apply(command, &mut host).unwrap();

    host.used_kb = 5120.0;
    widgets.refresh(&mut host);
    assert_eq!(widgets.entries()[0].value, "5120 KB");

    let edit = r#"root = TaskbarWidget("activity", 1, "Status", "Running")"#;
    widgets
        .apply(WidgetCommand::parse(edit).unwrap(), &mut host)
        .unwrap();
    assert_eq!(widgets.entries().len(), 1);
    assert_eq!(widgets.entries()[0].label(), "Status");
    assert!(widgets
        .apply(WidgetCommand::parse(edit).unwrap(), &mut host)
        .is_err());

    let missing_field = r#"root = TaskbarWidget("activity", 2, "Memory", mem.used_mb + " MB")
mem = Query("sys.mem", {}, {used_kb: 0})"#;
    assert_eq!(
        widgets.apply(WidgetCommand::parse(missing_field).unwrap(), &mut host),
        Err("No scalar field mem.used_mb".into())
    );
    assert_eq!(widgets.entries()[0].revision, 2);

    let undo = WidgetCommand::parse(r#"root = UndoWidget("activity", 2)"#).unwrap();
    widgets.apply(undo, &mut host).unwrap();
    assert_eq!(widgets.entries()[0].revision, 3);
    assert_eq!(widgets.entries()[0].value, "5120 KB");
    let undo_install = WidgetCommand::parse(r#"root = UndoWidget("activity", 3)"#).unwrap();
    widgets.apply(undo_install, &mut host).unwrap();
    assert!(widgets.entries().is_empty());
    assert!(host.syscalls.is_empty());
}

#[test]
fn widget_command_rejects_mixed_or_incomplete_programs() {
    let good = r#"root = TaskbarWidget("clock", 0, "Clock", "12:00")"#;
    for tail in [
        r##"change = Theme("#000000", "#000000", "#000000", "#000000")"##,
        r#"root = UndoWidget("clock", 1)"#,
        r#"clock = Query("sys.widget", {}, {})"#,
        r#"clock = Query("sys.rtc", {}, "#,
    ] {
        assert!(WidgetCommand::parse(&format!("{good}\n{tail}")).is_err());
    }
    assert!(WidgetCommand::parse(&format!("{good} extra")).is_err());
    assert!(WidgetCommand::parse(
        r#"root = TaskbarWidget("clock", 0, "Clock", @Syscall("proc.spawn"))"#
    )
    .is_err());
    assert!(
        WidgetCommand::parse(r#"root = TaskbarWidget("clock", 0, "Clock", clock.time)"#).is_err()
    );
}

#[test]
fn widget_snapshot_restores_live_queries_and_undo_history() {
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 4096.0,
    };
    let mut widgets = WidgetRegistry::default();
    for source in [
        r#"root = TaskbarWidget("activity", 0, "Memory", mem.used_kb + " KB")
mem = Query("sys.mem", {}, {used_kb: 0})"#,
        r#"root = TaskbarWidget("activity", 1, "Status", "Running")"#,
    ] {
        widgets
            .apply(WidgetCommand::parse(source).unwrap(), &mut host)
            .unwrap();
    }

    let snapshot = widgets.encode_snapshot();
    for len in 0..snapshot.len() {
        assert!(WidgetRegistry::decode_snapshot(&snapshot[..len]).is_none());
    }
    let mut restored = WidgetRegistry::decode_snapshot(&snapshot).unwrap();
    assert_eq!(restored.generation(), 2);
    assert_eq!(restored.entries()[0].revision, 2);
    restored.refresh(&mut host);
    assert_eq!(restored.entries()[0].label(), "Status");
    assert_eq!(restored.entries()[0].value, "Running");

    host.used_kb = 8192.0;
    let undo = restored.undo_command("activity").unwrap();
    restored.apply(undo, &mut host).unwrap();
    assert_eq!(restored.entries()[0].revision, 3);
    assert_eq!(restored.entries()[0].value, "8192 KB");
    let undo = restored.undo_command("activity").unwrap();
    restored.apply(undo, &mut host).unwrap();
    let empty = WidgetRegistry::decode_snapshot(&restored.encode_snapshot()).unwrap();
    assert!(empty.entries().is_empty());
    assert_eq!(empty.generation(), 4);
}

#[test]
fn theme_reply_is_a_single_readable_palette() {
    let source = r##"root = DesktopTheme("Pine", "#547180", "#D5D1C8", "#254F3E", "#151815")"##;
    let theme = ThemeDefinition::parse(source).unwrap();
    assert_eq!(theme.name, "Pine");
    assert_eq!(theme.desktop, 0x547180);
    assert!(ThemeDefinition::parse(&format!("{source}\nother = Window(\"Mixed\")")).is_err());
    assert!(ThemeDefinition::parse(&source.replace("#547180", "#+47180")).is_err());
    assert!(ThemeDefinition::parse(&source.replace("#151815", "#D5D1C8")).is_err());
}

#[test]
fn saved_theme_history_survives_undo_and_reset() {
    let pine = ThemeDefinition::parse(
        r##"root = DesktopTheme("Pine", "#547180", "#D5D1C8", "#254F3E", "#151815")"##,
    )
    .unwrap();
    let dusk = ThemeDefinition::parse(
        r##"root = DesktopTheme("Dusk", "#292740", "#38364D", "#644779", "#F3EFF5")"##,
    )
    .unwrap();
    let mut history = ThemeHistory::default();
    history.set(Some(pine.clone())).unwrap();
    history.set(Some(pine.clone())).unwrap();
    assert_eq!(history.generation(), 1);
    history.set(Some(dusk.clone())).unwrap();
    let snapshot = history.encode_snapshot();
    assert!(ThemeHistory::decode_snapshot(&snapshot[..snapshot.len() - 1]).is_none());
    let mut reopened = ThemeHistory::decode_snapshot(&snapshot).unwrap();
    assert_eq!(reopened.active(), Some(&dusk));
    reopened.undo().unwrap();
    assert_eq!(reopened.active(), Some(&pine));
    assert_eq!(reopened.generation(), 3);
    reopened.set(None).unwrap();
    let mut reopened = ThemeHistory::decode_snapshot(&reopened.encode_snapshot()).unwrap();
    assert!(reopened.active().is_none());
    reopened.undo().unwrap();
    assert_eq!(reopened.active(), Some(&pine));
}

#[test]
fn broken_middle_statement_in_thirteen_byte_chunks_reports_and_recovers() {
    let first = "root = Text(\"kept\")\r\n";
    let source = format!("{first}  broken = Text(,)\nlater = Divider()\n");
    let mut stream = StreamingParser::new();
    let mut errors = Vec::new();
    for chunk in source.as_bytes().chunks(13) {
        if let Err(error) = stream.push_chunk(core::str::from_utf8(chunk).unwrap()) {
            errors.push(error);
        }
    }
    assert_eq!(errors.len(), 1);
    let error = errors[0];
    assert_eq!(error.code, openui_core::ErrorCode::UnexpectedToken);
    assert_eq!(error.offset, first.len() + 2);
    assert!(error.to_string().starts_with("unexpected-token @byte 23"));
    assert!(stream.program.find("root").is_some());
    stream.finish().unwrap();
    assert!(stream.program.find("broken").is_none());
    assert!(stream.program.find("later").is_some());
    stream.reset();
    stream.push_chunk("root = Text(\"new").unwrap();
    assert_eq!(
        stream.finish().unwrap_err().code,
        openui_core::ErrorCode::UnterminatedStatement
    );
}

#[test]
fn diagnostics_distinguish_bad_calls_trailing_tokens_and_truncation() {
    use openui_core::ErrorCode::*;
    for (line, code) in [
        ("root = Text(\"unfinished", UnterminatedStatement),
        ("root = Text(1) garbage", UnexpectedToken),
        ("root = Surprise()", UnknownComponent),
        ("root = Button(\"click\", @Surprise())", UnknownAction),
        ("root = Window(1)", WrongArity),
        ("root = Button(\"click\", @Set($v))", WrongArity),
        ("label = Text(\"only a helper\")", NoRoot),
    ] {
        let mut stream = StreamingParser::new();
        let result = stream.push_chunk(line).and_then(|_| stream.finish());
        assert_eq!(result.unwrap_err().code, code, "{line}");
    }
}

#[test]
fn only_library_entries_are_implicit_and_explicit_root_wins() {
    let mut stream = StreamingParser::new();
    stream
        .push_chunk("$x = 1\na = Text($x)\nb = Query(\"sys.mem\")\n")
        .unwrap();
    assert_eq!(stream.program.root_name(), None);
    stream
        .push_chunk("w = Window(\"First\",400,240,[a])\nother = KernelPatch([w])\n")
        .unwrap();
    assert_eq!(stream.program.root_name(), Some("w"));
    stream.clone().finish().unwrap();
    let warning = stream.entry_warning().unwrap();
    assert_eq!(warning.code, openui_core::ErrorCode::NoRoot);
    assert_eq!(warning.offset, stream.program.find("w").unwrap().offset);
    stream.push_chunk("root = a\n").unwrap();
    assert_eq!(stream.program.root_name(), Some("root"));
    assert!(stream.entry_warning().is_none());
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 0.,
    };
    let result = Runtime::new().evaluate(&stream.program, &mut host).unwrap();
    assert_eq!(result.root.unwrap().kind, "Text");
}

#[test]
fn stream_budgets_apply_to_unfinished_and_replaced_input() {
    use openui_core::diagnostic::*;
    for source in [
        "x".repeat(MAX_SOURCE_BYTES + 1),
        "a = 1\n".repeat(MAX_STATEMENTS + 1),
        format!("root = {}1\n", "!".repeat(MAX_DEPTH)),
        format!("root = {}1\n", "[".repeat(MAX_DEPTH + 1)),
        format!("root = [{}0]\n", "1,".repeat(MAX_TOKENS_PER_STATEMENT)),
        format!("a = [{}0]\n", "1,".repeat(32)).repeat(MAX_NODES / 32),
    ] {
        let mut parser = StreamingParser::new();
        assert_eq!(
            parser.push_chunk(&source).unwrap_err().code,
            ErrorCode::BudgetExceeded
        );
    }
    let mut parser = StreamingParser::new();
    parser.push_chunk(&"x".repeat(MAX_SOURCE_BYTES)).unwrap();
    assert_eq!(parser.push_chunk("z").unwrap_err().offset, MAX_SOURCE_BYTES);
}

#[test]
fn expanded_dags_and_cycles_fail_before_defaults_or_mutations() {
    use openui_core::diagnostic::*;
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 0.,
    };
    let mut dag = String::from("n0 = Text(0)\n");
    for i in 0..11 {
        dag.push_str(&format!("n{} = Stack([n{i}, n{i}])\n", i + 1));
    }
    dag.push_str("root = n11\n");
    for source in [
        dag,
        "root = root\n".into(),
        format!(
            "a = \"{}\"\nroot = [{}a]\n",
            "x".repeat(8192),
            "a,".repeat(20)
        ),
    ] {
        let mut parser = StreamingParser::new();
        parser
            .push_chunk("$v = 0\nchange = FsWrite(\"a\",\"b\")\n")
            .unwrap();
        parser.push_chunk(&source).unwrap();
        let mut runtime = Runtime::new();
        let err = runtime.evaluate(&parser.program, &mut host).unwrap_err();
        assert_eq!(err.code, ErrorCode::BudgetExceeded);
        assert!(err.offset > 0);
        assert!(runtime.vars.is_empty());
    }
}

#[test]
fn live_state_cannot_bypass_expansion_budget() {
    use openui_core::diagnostic::*;
    let mut parser = StreamingParser::new();
    parser.push_chunk("root = Text($v + $v)\n").unwrap();
    let mut runtime = Runtime::new();
    runtime.set_var("v", Value::Str("a".repeat(MAX_EXPANDED_BYTES / 2 + 1)));
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 0.,
    };
    assert_eq!(
        runtime
            .evaluate(&parser.program, &mut host)
            .unwrap_err()
            .code,
        ErrorCode::BudgetExceeded
    );
}

#[test]
fn exact_stream_limit_includes_the_wire_newline() {
    use openui_core::diagnostic::*;
    let source = "root = Divider()";
    let mut stream = StreamingParser::new();
    let padding = " ".repeat(MAX_SOURCE_BYTES - source.len() - 1);
    stream.push_chunk(&format!("{source}{padding}\n")).unwrap();
    stream.finish().unwrap();
    let error = stream.push_chunk("x").unwrap_err();
    assert_eq!(error.code, ErrorCode::BudgetExceeded);
    assert_eq!(stream.push_chunk("root = Text(1)\n"), Err(error));
    assert_eq!(stream.finish(), Err(error));
}

#[test]
fn implicit_window_uses_the_latest_definition_offsets() {
    let mut parser = StreamingParser::new();
    parser
        .push_chunk("a = Text(1)\nb = Window(\"B\",400,200,[])\na = Window(\"A\",400,200,[])\n")
        .unwrap();
    parser.finish().unwrap();
    assert_eq!(parser.program.root_name(), Some("b"));
    assert_eq!(
        parser.entry_warning().unwrap().offset,
        "a = Text(1)\n".len()
    );
}

#[test]
fn token_limit_counts_only_tokens() {
    use openui_core::parser::parse_statement_str;
    let exact = format!("a = [{}]", "0,".repeat(254));
    for suffix in ["", "   ", " # note", " // note"] {
        parse_statement_str(&format!("{exact}{suffix}")).unwrap();
    }
    assert_eq!(
        parse_statement_str(&format!("{exact} 1")).unwrap_err().code,
        openui_core::ErrorCode::BudgetExceeded
    );
}

#[test]
fn missing_entries_are_distinct_from_mutation_only_patches() {
    for (root, valid) in [
        ("missing", false),
        ("KernelPatch([missing])", false),
        ("KernelPatch([op])", true),
    ] {
        let mut p = StreamingParser::new();
        p.push_chunk(&format!("op = FsWrite(\"file\",\"text\")\nroot = {root}\n"))
            .unwrap();
        p.finish().unwrap();
        assert_eq!(p.program.is_mutation_only_patch(), valid);
    }
}

#[test]
fn query_values_are_bounded_before_default_or_tree_publication() {
    use openui_core::diagnostic::*;
    struct Large(usize);
    impl KernelHost for Large {
        fn query(&mut self, _: &str, _: &Value) -> Option<Value> {
            Some(Value::Str("x".repeat(self.0)))
        }
        fn syscall(&mut self, _: &str, _: &Value) -> Value {
            unreachable!()
        }
    }
    for (body, size) in [
        (
            "$x = Query(\"large\")\nroot = Text($x)",
            MAX_EXPANDED_BYTES + 1,
        ),
        ("root = Text(Query(\"large\"))", MAX_EXPANDED_BYTES + 1),
        (
            "root = Row([Text(Query(\"a\")), Text(Query(\"b\"))])",
            MAX_EXPANDED_BYTES / 2,
        ),
        (
            "$x = Query(\"large\")\nroot = Text($x + $x)",
            MAX_EXPANDED_BYTES / 2 + 1,
        ),
        (
            "$x = Query(\"a\")\n$y = Query(\"b\")\nroot = Text(0)",
            MAX_EXPANDED_BYTES / 2 + 1,
        ),
        (
            "$x = Query(\"a\")\nroot = Row([Text($x + $x),Text(Query(\"b\"))])",
            MAX_EXPANDED_BYTES / 3 + 1,
        ),
    ] {
        let mut p = StreamingParser::new();
        p.push_chunk(&format!("op = FsWrite(\"a\",\"b\")\n{body}\n"))
            .unwrap();
        p.finish().unwrap();
        let mut rt = Runtime::new();
        let err = rt.evaluate(&p.program, &mut Large(size)).unwrap_err();
        assert_eq!(err.code, ErrorCode::BudgetExceeded);
        assert!(err.offset > 0);
        assert!(rt.vars.is_empty() && rt.defaults.is_empty());
        assert_eq!(
            rt.evaluate(&p.program, &mut Large(1))
                .unwrap()
                .new_mutations
                .len(),
            1
        );
    }
}

#[test]
fn rejected_growth_preserves_render_reset_and_completed_action_prefix() {
    let mut p = StreamingParser::new();
    p.push_chunk(&format!(r#"$s = "{}"
root = Column([Text($s), Button("Grow", Action([@Syscall("before"), @CloseWindow(), @Set($s, $s + $s), @Syscall("after")])), Button("Reset", @Reset($s))])
"#, "g".repeat(8192))).unwrap();
    p.finish().unwrap();
    let mut rt = Runtime::new();
    let mut host = MockHost {
        syscalls: vec![],
        used_kb: 0.,
    };
    let row = rt.evaluate(&p.program, &mut host).unwrap().root.unwrap();
    let grow = row.children_arg(0)[1].action_arg(1).unwrap();
    rt.run_actions(grow, &p.program, &mut host).unwrap();
    // Even a final Set with no following step must check its proposed binding.
    let rejected = rt
        .run_actions(&grow[2..3], &p.program, &mut host)
        .unwrap_err();
    assert_eq!(rejected.completed, 0);
    assert_eq!(
        rejected.diagnostic.code,
        openui_core::ErrorCode::BudgetExceeded
    );
    let err = rt.run_actions(grow, &p.program, &mut host).unwrap_err();
    assert_eq!(err.diagnostic.code, openui_core::ErrorCode::BudgetExceeded);
    assert_eq!(err.completed, 2);
    assert_eq!(err.external.len(), 1);
    assert_eq!(err.external[0].name, "CloseWindow");
    assert_eq!(
        host.syscalls
            .iter()
            .map(|s| s.0.as_str())
            .collect::<Vec<_>>(),
        ["before", "after", "before"]
    );
    let row = rt.evaluate(&p.program, &mut host).unwrap().root.unwrap();
    assert_eq!(row.children_arg(0)[0].display_arg(0).len(), 16384);
    rt.run_actions(
        row.children_arg(0)[2].action_arg(1).unwrap(),
        &p.program,
        &mut host,
    )
    .unwrap();
    assert_eq!(rt.get_var("s").as_str().unwrap().len(), 8192);
}
