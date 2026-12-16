use openui_core::approval::{Approvals, Pending, Stage};
use openui_core::KernelMutation::*;
use openui_core::{KernelHost, KernelMutation, Runtime, StreamingParser, Value};
use std::collections::BTreeMap;

struct Host;
impl KernelHost for Host {
    fn query(&mut self, _: &str, _: &Value) -> Option<Value> {
        None
    }
    fn syscall(&mut self, _: &str, _: &Value) -> Value {
        panic!("unexpected syscall")
    }
}

fn write(body: &str) -> KernelMutation {
    FsWrite {
        path: "/note".into(),
        content: body.into(),
    }
}

fn proposal(history: &Approvals, edits: &[KernelMutation]) -> Pending {
    let (now, pending) = history.stage(edits.to_vec());
    assert!(now.is_empty());
    let Stage::Pending(batch) = pending else {
        panic!("expected a proposal")
    };
    batch
}

#[test]
fn theme_is_immediate_and_every_other_resource_is_held() {
    let edits = vec![
        write("hello"),
        KernelModule {
            name: "s".into(),
            kind: "canvas".into(),
            code: "return 0;".into(),
        },
        SyscallDef {
            name: "draw".into(),
            code: "return 1;".into(),
            description: "demo".into(),
        },
        KernelTask {
            name: "refresh".into(),
            hz: 4,
            module: "s".into(),
        },
        HardwareDriver {
            device: "pcspeaker".into(),
            config: Value::Null,
        },
    ];
    let theme = Theme {
        bg: 0,
        surface: 1,
        accent: 2,
        text: 3,
    };
    let mut history = Approvals::default();
    let (now, pending) = history.stage(vec![theme.clone()]);
    assert_eq!(now, [theme.clone()]);
    assert!(matches!(pending, Stage::VisualOnly));
    let mut mixed = edits.clone();
    mixed.insert(2, theme.clone());
    let (now, pending) = history.stage(mixed);
    assert_eq!(now, [theme]);
    let Stage::Pending(pending) = pending else {
        panic!("expected mixed proposal")
    };
    let shown = pending.reference();
    assert_eq!(pending.changes(), edits);
    let id = pending.id();
    assert_eq!(history.approve(pending, id).unwrap(), edits);
    assert!(
        matches!(history.stage(edits).1, Stage::AlreadyApproved { count: 5, reference } if reference == shown)
    );
}

#[test]
fn only_an_approved_snapshot_writes_once_and_discard_never_grants_consent() {
    let mut history = Approvals::default();
    let mut files = BTreeMap::from([(String::from("/note"), String::from("old"))]);
    let edits = [write("new")];
    drop(proposal(&history, &edits));
    let batch = proposal(&history, &edits);
    let shown = batch.id();
    let duplicate = proposal(&history, &edits);
    assert_eq!(files["/note"], "old");
    for effect in history.approve(batch, shown).unwrap() {
        let FsWrite { path, content } = effect else {
            panic!()
        };
        files.insert(path, content);
    }
    assert_eq!(files["/note"], "new");
    assert!(history.approve(duplicate, shown).is_none());
    assert!(matches!(
        history.stage(edits.to_vec()).1,
        Stage::AlreadyApproved { count: 1, .. }
    ));
    let changed = proposal(&history, &[write("NEW")]);
    assert_ne!(changed.id(), shown);
    assert!(history.approve(changed, shown).is_none());
    assert!(matches!(
        history.stage(vec![write("NEW")]).1,
        Stage::Pending(_)
    ));
}

#[test]
fn fingerprint_covers_hidden_fields_type_boundaries_order_and_numeric_precision() {
    let history = Approvals::default();
    let id = |v: Vec<_>| proposal(&history, &v).id();
    let syscall = |desc: &str| SyscallDef {
        name: "demo".into(),
        code: "a".into(),
        description: desc.into(),
    };
    let module = |code: &str| KernelModule {
        name: "demo".into(),
        kind: "task".into(),
        code: code.into(),
    };
    let device = |n| HardwareDriver {
        device: "pit".into(),
        config: Value::Object(vec![("hz".into(), Value::Num(n))]),
    };
    assert_ne!(id(vec![syscall("A")]), id(vec![syscall("B")]));
    assert_ne!(id(vec![module("a")]), id(vec![module("b")]));
    assert_ne!(id(vec![device(1.001)]), id(vec![device(1.002)]));
    assert_ne!(
        id(vec![write("1"), write("2")]),
        id(vec![write("2"), write("1")])
    );
    assert_ne!(
        id(vec![write("ab")]),
        id(vec![FsWrite {
            path: "/notea".into(),
            content: "b".into()
        }])
    );
}

#[test]
fn streaming_waits_for_last_definition_and_resolves_forward_references() {
    let mut parser = StreamingParser::new();
    let mut runtime = Runtime::new();
    runtime.set_streaming(true);
    for line in [
        "root = Window(\"Files\", 440, 220, [Text(\"Preview\")])",
        "w = FsWrite(\"/note\", \"first\")",
        "w = FsWrite(\"/note\", content)",
        "content = \"last\"",
    ] {
        parser.push_chunk(&format!("{line}\n")).unwrap();
        let frame = runtime.evaluate(&parser.program, &mut Host).unwrap();
        assert!(frame.root.is_some());
        assert!(frame.new_mutations.is_empty());
    }
    parser.finish().unwrap();
    runtime.set_streaming(false);
    let result = runtime.evaluate(&parser.program, &mut Host).unwrap();
    assert_eq!(result.new_mutations, [write("last")]);
    assert!(runtime
        .evaluate(&parser.program, &mut Host)
        .unwrap()
        .new_mutations
        .is_empty());
}

#[test]
fn driver_preview_names_the_hardware_and_effective_rate() {
    let change = |name: &str, key: &str, hz| HardwareDriver {
        device: name.into(),
        config: Value::Object(vec![(key.into(), Value::Num(hz))]),
    };
    let speaker = change("synth", "baseHz", 440.0).effect();
    assert!(
        speaker.contains("PC speaker") && speaker.contains("synth") && speaker.contains("440 Hz")
    );
    assert!(change("PCSpeaker", "baseHz", 440.0)
        .effect()
        .contains("PC speaker"));
    for name in ["not-audio", "timers", "pitfall", "speaker-test"] {
        assert!(change(name, "hz", 100.0)
            .effect()
            .contains("without changing hardware"));
    }
    let timer = change("timer", "hz", 100.0).effect();
    assert!(timer.contains("PIT") && timer.contains("100 Hz"));
    assert!(change("timer", "hz", 1.0)
        .effect()
        .contains("without changing hardware"));
}
