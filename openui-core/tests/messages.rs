use openui_core::{
    eval::ResolvedAction, message::*, tools::Status, KernelHost, Program, Runtime, StreamingParser,
    Value,
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Host {
    calls: Vec<String>,
    n: i32,
    fail: bool,
}

impl KernelHost for Host {
    fn query(&mut self, name: &str, args: &Value) -> Option<Value> {
        self.calls.push(format!(
            "{name} {}",
            args.get_field("id").to_display_string()
        ));
        if self.fail {
            return None;
        }
        match name {
            "large" => Some(Value::Str(
                "x".repeat(openui_core::diagnostic::MAX_EXPANDED_BYTES + 1),
            )),
            "read" => Some(Value::Num(self.n as f64)),
            "empty" => Some(Value::Array(vec![])),
            "copy" => Some(args.get_field("id")),
            _ => None,
        }
    }
    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        self.calls.push(name.into());
        if name != "save" || self.fail {
            return Value::Null;
        }
        self.n = args.get_field("n").as_i64() as i32;
        Value::Num(self.n as f64)
    }
}

fn parse(source: &str) -> Program {
    let mut parser = StreamingParser::new();
    parser.push_chunk(source).unwrap();
    parser.finish().unwrap();
    parser.program
}

#[test]
fn round_trip_restores_typed_edits_without_replaying_declarations() {
    let source = r#"root = Window("Note", 440, 300, [field])
$name = "default"
field = TextField("Note", $name)
write = FsWrite("/file", "do not replay")
"#;
    let vars = BTreeMap::from([
        (
            "name".into(),
            Value::Str("edited\n]]>openui:content?x=1 😀".into()),
        ),
        (
            "settings".into(),
            Value::object_from(vec![(
                "list",
                Value::Array(vec![Value::Bool(true), Value::Num(2.5), Value::Null]),
            )]),
        ),
    ]);
    let raw = Message::store(source, &vars).unwrap();
    assert!(raw.starts_with("]]>openui:content\n"));
    assert!(raw.ends_with("]]>openui:end\n"));
    let msg = Message::parse(&raw).unwrap();
    assert!(msg.complete);
    assert_eq!(msg.source, source);
    assert_eq!(msg.vars().unwrap(), vars);
    let mut rt = Runtime::new();
    let p = parse(&msg.source);
    rt.hydrate(&p, msg.vars().unwrap());
    let view = rt.evaluate(&p, &mut Host::default()).unwrap();
    assert!(view.new_mutations.is_empty());
    assert_eq!(
        view.root.unwrap().children_arg(3)[0].display_arg(1),
        vars["name"].to_display_string()
    );
    assert_eq!(rt.defaults["name"], Value::Str("default".into()));
}

#[test]
fn retries_unknown_sections_and_unfinished_messages() {
    let m=Message::parse("cut\n]]>openui:context\n{}\n]]>openui:end\ncut]]>openui:content?library=a%401\r\ntext\r\n]]>openui:future\r\nhidden\r\n]]>openui:context\r\n{\"formState\":{\"x\":1}}").unwrap();
    assert_eq!(m.source, "text");
    assert_eq!(m.vars().unwrap()["x"], Value::Num(1.));
    assert!(!m.complete);
    assert_eq!(
        Message::parse("plain\n]]>openui:end\ntail").unwrap().source,
        "plaintail"
    );
    assert!(Message::parse("]]>openui:context\n{").is_err());
    assert!(Message::store("bad]]>openui:content", &BTreeMap::new()).is_err());
}

#[test]
fn source_context_and_envelope_have_independent_byte_limits() {
    let too_deep = format!("]]>openui:context\n{}{}", "[".repeat(100), "]".repeat(100));
    assert_eq!(
        Message::parse(&too_deep).unwrap_err(),
        "message context too deep"
    );
    let source = "x".repeat(CONTENT_BYTES);
    let vars = BTreeMap::from([("s".into(), Value::Str("a".repeat(CONTEXT_BYTES - 23)))]);
    let encoded = Message::store(&source, &vars).unwrap();
    assert!(encoded.len() > CONTENT_BYTES && encoded.len() <= MESSAGE_BYTES);
    assert_eq!(Message::parse(&encoded).unwrap().source, source);
    assert!(Message::store(&(source + "x"), &vars).is_err());
    assert!(Message::parse(&format!(
        "]]>openui:context\n\"{}\"",
        "a".repeat(CONTEXT_BYTES)
    ))
    .is_err());
    assert!(Message::parse(&format!(
        "{}]]>openui:content\nok",
        "a".repeat(MESSAGE_BYTES)
    ))
    .is_err());
}

const TOOLS: &str = r#"root = Window("Tools", 440, 300, [counter, result, save, refresh])
$n = 7
$done = false
counter = Text(q)
result = Text(m.status)
save = Button("Save", Action([@Run(m), @Set($done, true)]))
refresh = Button("Retry", @Run(q))
m = Mutation("save", {n: $n})
q = Query("read", {}, 99)
dependent = Query("copy", {id: alias}, 0)
alias = q
"#;

fn view(rt: &mut Runtime, p: &Program, h: &mut Host) -> openui_core::UiNode {
    rt.evaluate(p, h).unwrap().root.unwrap()
}
fn actions(rt: &mut Runtime, p: &Program, h: &mut Host, i: usize) -> Vec<ResolvedAction> {
    view(rt, p, h).children_arg(3)[i]
        .action_arg(1)
        .unwrap()
        .to_vec()
}

#[test]
fn loading_failed_refresh_and_successful_empty_are_distinct() {
    let p = parse(TOOLS);
    let mut h = Host::default();
    let mut rt = Runtime::new();
    let window = view(&mut rt, &p, &mut h);
    assert_eq!(window.children_arg(3)[0].display_arg(0), "99");
    assert_eq!(window.children_arg(3)[1].display_arg(0), "idle");
    assert!(h.calls.is_empty());
    rt.poll_tools(&p, &mut h, 0).unwrap();
    assert_eq!(rt.tool_state("q").unwrap().status, Status::Loading);
    rt.poll_tools(&p, &mut h, 1).unwrap();
    rt.poll_tools(&p, &mut h, 2).unwrap();
    let retry = actions(&mut rt, &p, &mut h, 3);
    h.fail = true;
    rt.run_actions(&retry, &p, &mut h).unwrap();
    rt.poll_tools(&p, &mut h, 3).unwrap();
    assert_eq!(
        view(&mut rt, &p, &mut h).children_arg(3)[0].display_arg(0),
        "0"
    );
    rt.poll_tools(&p, &mut h, 4).unwrap();
    assert_eq!(rt.tool_state("q").unwrap().status, Status::Error);
    assert!(rt.tool_notice().unwrap().contains("Error: q"));
    let attempts = h.calls.len();
    rt.poll_tools(&p, &mut h, 5).unwrap();
    assert_eq!(h.calls.len(), attempts);
    h.fail = false;
    h.n = 42;
    rt.run_actions(&retry, &p, &mut h).unwrap();
    for ms in 6..9 {
        rt.poll_tools(&p, &mut h, ms).unwrap();
    }
    assert_eq!(
        rt.tool_state("dependent").unwrap().data,
        Some(Value::Num(42.))
    );
    assert!(rt.tool_notice().is_none());
    let mut rt = Runtime::new();
    let p = parse("root = Text(empty)\nempty = Query(\"empty\", {}, null)");
    for i in 0..2 {
        rt.poll_tools(&p, &mut h, i).unwrap();
    }
    let empty = rt.tool_state("empty").unwrap();
    assert_eq!(empty.status, Status::Success);
    assert_eq!(empty.data, Some(Value::Array(vec![])));
}

#[test]
fn mutation_uses_live_values_once_then_refreshes_in_dependency_order() {
    let p = parse(TOOLS);
    let mut h = Host::default();
    let mut rt = Runtime::new();
    let save = actions(&mut rt, &p, &mut h, 2);
    for i in 0..3 {
        rt.poll_tools(&p, &mut h, i).unwrap();
    }
    h.calls.clear();
    rt.set_var("n", Value::Num(8.));
    rt.run_actions(&save, &p, &mut h).unwrap();
    rt.run_actions(&save, &p, &mut h).unwrap();
    assert_eq!(
        view(&mut rt, &p, &mut h).children_arg(3)[1].display_arg(0),
        "loading"
    );
    assert_eq!(rt.get_var("done"), Value::Bool(false));
    let tail = rt.poll_tools(&p, &mut h, 4).unwrap();
    rt.run_actions(&tail, &p, &mut h).unwrap();
    assert_eq!(rt.get_var("done"), Value::Bool(true));
    assert_eq!(rt.tool_state("m").unwrap().data, Some(Value::Num(8.)));
    for i in 5..9 {
        rt.poll_tools(&p, &mut h, i).unwrap();
    }
    assert_eq!(h.calls, ["save", "read ", "copy 8"]);
    let window = view(&mut rt, &p, &mut h);
    assert_eq!(window.children_arg(3)[0].display_arg(0), "8");
    assert_eq!(window.children_arg(3)[1].display_arg(0), "success");
    rt.set_var("done", Value::Bool(false));
    h.fail = true;
    rt.run_actions(&save, &p, &mut h).unwrap();
    assert!(rt.poll_tools(&p, &mut h, 10).unwrap().is_empty());
    assert_eq!(rt.get_var("done"), Value::Bool(false));
    assert_eq!(
        view(&mut rt, &p, &mut h).children_arg(3)[1].display_arg(0),
        "error"
    );
}

#[test]
fn stale_args_are_replaced_and_cycles_never_dispatch() {
    let p = parse("root = Text(c)\nc = Query(\"copy\", {id:alias}, 0, 2)\nalias = $id");
    let mut rt = Runtime::new();
    let mut h = Host::default();
    rt.set_var("id", Value::Num(3.));
    rt.poll_tools(&p, &mut h, 0).unwrap();
    rt.set_var("id", Value::Num(5.));
    for ms in [1, 2, 2001, 2002, 2003] {
        rt.poll_tools(&p, &mut h, ms).unwrap();
    }
    assert_eq!(h.calls, ["copy 5", "copy 5"]);
    let cycle = parse(
        r#"root = Text(a)
a = Query("copy", {id:b}, 0)
b = Query("copy", {id:a}, 0)"#,
    );
    let err = Runtime::new().poll_tools(&cycle, &mut h, 0).unwrap_err();
    assert_eq!(err.code, openui_core::ErrorCode::BudgetExceeded);
    assert_eq!(h.calls, ["copy 5", "copy 5"]);
}

#[test]
fn oversized_polled_result_is_rejected_before_caching() {
    let p = parse("root = Text(q)\nq = Query(\"large\", {}, 0)");
    let mut rt = Runtime::new();
    let mut host = Host::default();
    rt.poll_tools(&p, &mut host, 0).unwrap();
    let err = rt.poll_tools(&p, &mut host, 1).unwrap_err();
    assert_eq!(err.code, openui_core::ErrorCode::BudgetExceeded);
    assert_eq!(err.offset, p.find("q").unwrap().offset);
    assert!(rt.tool_state("q").unwrap().data.is_none());
}
