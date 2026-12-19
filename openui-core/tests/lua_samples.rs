//! The free-state Lua samples also have to be valid OpenUI Lang for the core.
//! They use no host queries, so a no-op host is enough to evaluate and drive them.
use openui_core::{KernelHost, Runtime, StreamingParser, UiNode, Value};

struct Offline;

impl KernelHost for Offline {
    fn query(&mut self, name: &str, _: &Value) -> Option<Value> {
        panic!("sample should not query the host: {name}");
    }
    fn syscall(&mut self, name: &str, _: &Value) -> Value {
        panic!("sample should not run a syscall: {name}");
    }
}

fn load(source: &str) -> (openui_core::Program, Runtime, UiNode) {
    let mut parser = StreamingParser::new();
    for line in source.split_inclusive('\n') {
        assert!(line.len() <= 4092);
        parser.push_chunk(line).unwrap();
    }
    parser.finish().unwrap();
    let mut runtime = Runtime::new();
    let frame = runtime.evaluate(&parser.program, &mut Offline).unwrap();
    assert!(frame.new_mutations.is_empty());
    let root = frame.root.unwrap();
    assert_eq!(root.kind, "Window");
    (parser.program, runtime, root)
}

fn find<'a>(node: &'a UiNode, label: &str) -> Option<&'a UiNode> {
    if node.kind == "Button" && node.display_arg(0) == label {
        return Some(node);
    }
    for index in 0..node.args.len() {
        for child in node.children_arg(index) {
            if let Some(found) = find(child, label) {
                return Some(found);
            }
        }
        if let Some(openui_core::eval::UiProp::Node(child)) = node.args.get(index) {
            if let Some(found) = find(child, label) {
                return Some(found);
            }
        }
    }
    None
}

fn click(program: &openui_core::Program, runtime: &mut Runtime, win: &UiNode, label: &str) -> UiNode {
    let steps = find(win, label)
        .unwrap_or_else(|| panic!("missing button {label}: {}", text(win)))
        .action_arg(1)
        .unwrap()
        .to_vec();
    runtime.run_actions(&steps, program, &mut Offline).unwrap();
    runtime.evaluate(program, &mut Offline).unwrap().root.unwrap()
}

fn text(win: &UiNode) -> String {
    let mut out = String::new();
    fn walk(node: &UiNode, out: &mut String) {
        for index in 0..node.args.len() {
            match node.args.get(index) {
                Some(openui_core::eval::UiProp::Val(Value::Str(s))) => {
                    out.push_str(s);
                    out.push(' ');
                }
                Some(openui_core::eval::UiProp::Node(child)) => walk(child, out),
                _ => {
                    for child in node.children_arg(index) {
                        walk(child, out);
                    }
                }
            }
        }
    }
    walk(win, &mut out);
    out
}

#[test]
fn pomodoro_ticks_completes_and_resets() {
    let source = include_str!("../../openui-lua/samples/pomodoro.oui");
    let (program, mut runtime, win) = load(source);
    let fresh = text(&win);
    assert!(fresh.contains("Elapsed 0:00"), "{fresh}");
    assert!(fresh.contains("Remaining 25:00"), "{fresh}");

    let win = click(&program, &mut runtime, &win, "Tick 5 min");
    let win = click(&program, &mut runtime, &win, "Tick 5 min");
    let win = click(&program, &mut runtime, &win, "Tick 5 min");
    assert!(text(&win).contains("Elapsed 15:00"), "{}", text(&win));
    assert!(text(&win).contains("Remaining 10:00"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Lap");
    assert_eq!(runtime.get_var("label"), Value::Str("15:00 marked".into()));
    assert!(text(&win).contains("1 laps logged"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Tick 5 min");
    assert!(text(&win).contains("Complete"), "{}", text(&win));
    assert!(text(&win).contains("Remaining 0:00"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Reset block");
    assert_eq!(text(&win), fresh);
}

#[test]
fn ledger_settles_charges_and_discards() {
    let source = include_str!("../../openui-lua/samples/ledger.oui");
    let (program, mut runtime, win) = load(source);
    let fresh = text(&win);
    assert!(fresh.contains("Total 0 min at 20 per hour"), "{fresh}");

    let win = click(&program, &mut runtime, &win, "Add 25 min");
    let win = click(&program, &mut runtime, &win, "Add 25 min");
    assert!(text(&win).contains("Running 50 min"), "{:?}", text(&win));
    assert!(text(&win).contains("Total 17 min at 20 per hour"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Keep");
    assert!(text(&win).contains("Settled 17 min"), "{}", text(&win));
    assert!(text(&win).contains("Running 0 min"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Rate 60");
    let win = click(&program, &mut runtime, &win, "Add 25 min");
    assert!(text(&win).contains("Total 42 min at 60 per hour"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Discard");
    assert!(text(&win).contains("Settled 17 min"), "{}", text(&win));
    assert!(text(&win).contains("Running 0 min"), "{}", text(&win));

    let win = click(&program, &mut runtime, &win, "Reset all");
    assert_eq!(text(&win), fresh);
}

