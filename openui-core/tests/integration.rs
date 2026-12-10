use openui_core::{HostCall, KernelHost, KernelMutation, KuiVm, Runtime, StreamingParser, Value};

struct MockHost {
    syscalls: Vec<(String, Value)>,
}

impl KernelHost for MockHost {
    fn query(&mut self, name: &str, _args: &Value) -> Option<Value> {
        match name {
            "sys.mem" => Some(Value::object_from(vec![
                ("used_kb", Value::Num(4096.0)),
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
    let mut host = MockHost { syscalls: vec![] };
    let mut mutations = vec![];

    // Feed character-by-character chunks to verify live streaming!
    for chunk in script.as_bytes().chunks(13) {
        let s = std::str::from_utf8(chunk).unwrap();
        parser.push_chunk(s);
        let res = rt.evaluate(&parser.program, &mut host);
        mutations.extend(res.new_mutations);
    }
    parser.finish();
    let res = rt.evaluate(&parser.program, &mut host);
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
    rt.run_actions(actions, &parser.program, &mut host);
    assert_eq!(rt.get_var("bpm"), Value::Num(180.0));
    assert_eq!(host.syscalls.len(), 1);
    assert_eq!(host.syscalls[0].0, "pcspeaker.tone");

    let res2 = rt.evaluate(&parser.program, &mut host);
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
