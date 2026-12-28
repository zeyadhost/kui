extern crate alloc;
#[path = "../../kernel/src/vm_tasks.rs"]
mod vm_tasks;
use openui_core::{
    approval::Approvals, tools::Status, KernelHost, Runtime, StreamingParser, Value, VmError,
};
use vm_tasks::{Edit, Scheduler};

fn args(hz: f64) -> Value {
    Value::object_from(vec![
        ("name", Value::Str("pulse".into())),
        ("hz", Value::Num(hz)),
    ])
}

fn running() -> Scheduler {
    let mut tasks = Scheduler::default();
    tasks.schedule("pulse".into(), "interval".into(), 2, 0);
    tasks
}

#[test]
fn queries_distinguish_absent_missing_module_success_and_vm_fault() {
    let mut tasks = running();
    assert_eq!(
        tasks.detail("missing").get_field("present"),
        Value::Bool(false)
    );
    tasks.poll(50, 100, |_, _| None);
    assert_eq!(tasks.detail("pulse").get_field("runs"), Value::Num(0.));
    tasks.poll(100, 100, |module, step| {
        assert_eq!((module, step), ("interval", 1));
        Some(Ok(-42))
    });
    let row = tasks.detail("pulse");
    let list = tasks.list();
    for (column, field) in [
        ("modules", "module"),
        ("runs", "runs"),
        ("hz", "hz"),
        ("paused", "paused"),
    ] {
        assert_eq!(list.get_field(column).get_index(0), row.get_field(field));
    }
    assert_eq!(row.get_field("last"), Value::Num(-42.));
    tasks.poll(150, 100, |_, _| Some(Err(VmError::FuelExhausted)));
    let row = tasks.detail("pulse");
    assert_eq!(row.get_field("runs"), Value::Num(2.));
    assert_eq!(row.get_field("last"), Value::Null);
    assert_eq!(row.get_field("fault"), Value::Bool(true));
}

#[test]
fn pause_rate_resume_stop_require_commit_and_never_catch_up() {
    let mut tasks = running();
    let input = args(10.);
    let pause = tasks.propose("task.pause", &input, 100).unwrap();
    assert!(tasks.propose("task.resume", &input, 100).is_err());
    tasks.poll(50, 100, |_, _| Some(Ok(50)));
    assert_eq!(tasks.detail("pulse").get_field("runs"), Value::Num(1.));
    tasks.apply(pause, 51, 100, |_| panic!()).unwrap();
    assert!(tasks.propose("task.pause", &input, 100).is_err());
    let rate = tasks.propose("task.rate", &input, 100).unwrap();
    assert!(rate.effect().contains("10 Hz"));
    assert_eq!(tasks.detail("pulse").get_field("hz"), Value::Num(2.));
    tasks.apply(rate, 52, 100, |_| panic!()).unwrap();
    tasks.poll(5000, 100, |_, _| panic!("ran while paused"));
    let resume = tasks.propose("task.resume", &input, 100).unwrap();
    tasks.apply(resume, 5000, 100, |_| panic!()).unwrap();
    tasks.poll(5009, 100, |_, _| panic!("early dispatch"));
    tasks.poll(5010, 100, |_, step| {
        assert_eq!(step, 2);
        Some(Ok(10))
    });
    let stop = tasks.propose("task.stop", &input, 100).unwrap();
    assert_eq!(tasks.detail("pulse").get_field("runs"), Value::Num(2.));
    tasks.apply(stop, 5011, 100, |_| panic!()).unwrap();
    assert_eq!(tasks.count(), 0);
    assert!(tasks.propose("task.stop", &input, 100).is_err());
}

#[test]
fn stale_reviews_cannot_target_a_replaced_task_module_or_timer() {
    let mut tasks = running();
    for op in ["task.rate", "task.pause", "task.stop"] {
        let old = tasks.propose(op, &args(3.), 100).unwrap();
        tasks.schedule("pulse".into(), "interval".into(), 2, 0);
        assert!(tasks.apply(old, 0, 100, |_| panic!()).is_err());
        let old = tasks.propose(op, &args(3.), 100).unwrap();
        tasks.module_replaced("interval");
        assert!(tasks.apply(old, 0, 100, |_| panic!()).is_err());
    }
    let timer = tasks.propose("pit.set_hz", &args(250.), 100).unwrap();
    assert!(tasks.apply(timer, 0, 120, |_| panic!()).is_err());
    let mut rate = 100;
    let timer = tasks.propose("pit.set_hz", &args(250.), rate).unwrap();
    tasks.apply(timer, 0, rate, |hz| rate = hz).unwrap();
    assert_eq!(rate, 250);
    for n in [0., 1.5, 1001., f64::NAN, f64::INFINITY] {
        assert!(tasks.propose("pit.set_hz", &args(n), rate).is_err());
        assert!(tasks.propose("task.rate", &args(n), rate).is_err());
    }
    assert!(tasks.propose("task.rate", &args(101.), rate).is_err());
    assert!(tasks.propose("pit.set_hz", &args(19.), rate).is_err());
}

struct Guard;
impl KernelHost for Guard {
    fn requires_review(&self, tool: &str) -> bool {
        Edit::handles(tool)
    }
    fn query(&mut self, _: &str, _: &Value) -> Option<Value> {
        None
    }
    fn syscall(&mut self, _: &str, _: &Value) -> Value {
        panic!("review bypass")
    }
}

#[test]
fn direct_and_named_controls_suspend_and_discard_cancels_the_tail() {
    for tool in [
        "task.pause",
        "task.resume",
        "task.rate",
        "task.stop",
        "pit.set_hz",
    ] {
        for direct in [false, true] {
            let action = if direct {
                r#"@Syscall($tool, {name: "pulse", hz: $rate})"#
            } else {
                "@Run(change)"
            };
            let mut parser = StreamingParser::new();
            parser
                .push_chunk(&format!(
                    r#"$tool = "{tool}"
$rate = 50
$done = false
change = Mutation($tool, {{name: "pulse", hz: $rate}})
root = Button("Apply", Action([{action}, @Set($done, true)]))
"#
                ))
                .unwrap();
            parser.finish().unwrap();
            let p = &parser.program;
            let mut approvals = Approvals::default();
            let mut runtime = Runtime::new();
            let button = runtime.evaluate(p, &mut Guard).unwrap().root.unwrap();
            let actions = button.action_arg(1).unwrap();
            runtime.run_actions(actions, p, &mut Guard).unwrap();
            let call = runtime.take_review().unwrap();
            let id = approvals.action_id(&call);
            assert_eq!(call.tool, tool);
            runtime.poll_tools(p, &mut Guard, 5).unwrap();
            assert!(runtime.finish_review(call, Err("discarded")).is_empty());
            assert_eq!(runtime.get_var("done"), Value::Bool(false));
            if !direct {
                assert_eq!(runtime.tool_state("change").unwrap().status, Status::Error);
            }
            runtime.run_actions(actions, p, &mut Guard).unwrap();
            let call = runtime.take_review().unwrap();
            assert_ne!(approvals.action_id(&call), id);
            runtime.set_var("rate", Value::Num(77.));
            assert_eq!(call.args.get_field("hz"), Value::Num(50.));
            let tail = runtime.finish_review(call, Ok(Value::Bool(true)));
            runtime.run_actions(&tail, p, &mut Guard).unwrap();
            assert_eq!(runtime.get_var("done"), Value::Bool(true));
            if !direct {
                assert_eq!(
                    runtime.tool_state("change").unwrap().status,
                    Status::Success
                );
            }
        }
    }
}

#[test]
fn sampled_dashboards_cannot_bypass_review_with_run_or_syscall() {
    let mut parser = StreamingParser::new();
    parser.push_chunk(r#"root = Window("Clock", 480, 200, [Button("Slow", @Syscall("pit.set_hz", {hz: 100})), Button("Fast", @Run(fast))])
fast = Mutation("pit.set_hz", {hz: 250})
"#).unwrap();
    parser.finish().unwrap();
    let mut runtime = Runtime::sampled();
    let p = &parser.program;
    let win = runtime.evaluate(p, &mut Guard).unwrap().root.unwrap();
    for (button, hz) in win.children_arg(3).iter().zip([100., 250.]) {
        runtime
            .run_actions(button.action_arg(1).unwrap(), p, &mut Guard)
            .unwrap();
        let call = runtime.take_review().unwrap();
        assert_eq!(call.args.get_field("hz"), Value::Num(hz));
        runtime.finish_review(call, Err("discarded"));
    }
}

#[test]
fn pulse_stream_only_proposes_a_module_and_task_after_completion() {
    use openui_core::KernelMutation::{KernelModule, KernelTask};
    let mut parser = StreamingParser::new();
    let mut runtime = Runtime::new();
    runtime.set_streaming(true);
    for chunk in include_bytes!("../../bridge/examples/pulse.oui").chunks(13) {
        parser
            .push_chunk(std::str::from_utf8(chunk).unwrap())
            .unwrap();
        let frame = runtime.evaluate(&parser.program, &mut Guard).unwrap();
        assert!(frame.new_mutations.is_empty());
    }
    parser.finish().unwrap();
    runtime.set_streaming(false);
    let frame = runtime.evaluate(&parser.program, &mut Guard).unwrap();
    assert!(
        matches!(&frame.new_mutations[..], [KernelModule {name, ..}, KernelTask {module, hz: 2, ..}] if name == module)
    );
    assert!(frame.new_mutations.iter().all(|m| m.needs_approval()));
    assert_eq!(frame.root.unwrap().kind, "Window");
}

#[test]
fn offline_tasks_keep_elapsed_time_and_previous_value_across_faults() {
    use vm_tasks::Operation;
    let mut tasks = running();
    tasks.poll_elapsed(49, 100, |_, _| panic!("early dispatch"));
    tasks.poll_elapsed(51, 100, |module, dt| {
        assert_eq!((module, dt), ("interval", 51));
        Some(27)
    });
    let review = tasks.propose("task.stop", &args(2.), 100).unwrap();
    tasks.control("pulse", Operation::Pause);
    tasks.install("pulse".into(), "other".into(), 5);
    assert!(tasks.apply(review, 52, 100, |_| panic!()).is_err());
    tasks.poll_elapsed(100, 100, |_, _| panic!("resumed on install"));
    tasks.control("pulse", Operation::Resume);
    tasks.poll_elapsed(102, 100, |module, dt| {
        assert_eq!((module, dt), ("other", 51));
        None
    });
    let row = tasks.detail("pulse");
    assert_eq!(row.get_field("runs"), Value::Num(2.));
    assert_eq!(row.get_field("last"), Value::Num(27.));
    assert_eq!(row.get_field("fault"), Value::Bool(true));
    tasks.control("pulse", Operation::Rate(4));
    assert_eq!(tasks.entries().next(), Some(("pulse", 4)));
    tasks.control("pulse", Operation::Stop);
    assert_eq!(tasks.count(), 0);
}
