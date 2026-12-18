//! Stream the shared prompt and demo examples with real-sized query payloads.
use openui_core::{KernelHost, KernelMutation, Runtime, StreamingParser, UiNode, Value};

#[derive(Default)]
struct Machine {
    pcm: bool,
    played: Vec<i64>,
    reads: Vec<String>,
    workers: Vec<String>,
}

impl KernelHost for Machine {
    fn query(&mut self, name: &str, _: &Value) -> Option<Value> {
        use Value::{Array, Bool, Num, Str};
        self.reads.push(name.to_owned());
        let column = || Array(vec![Str("Device".into()); 32]);
        Some(Value::object_from(match name {
            "sys.mem" => vec![
                ("used_kb", Num(256.)),
                ("total_kb", Num(1024.)),
                ("free_kb", Num(768.)),
                ("ram_mb", Num(500.)),
                ("history", Array(vec![Num(256.); 24])),
            ],
            "sys.info" => vec![
                ("uptime_s", Num(17.)),
                ("pit_hz", Num(100.)),
                ("ticks", Num(1700.)),
                ("irqs", Num(1800.)),
                ("modules", Num(1.)),
                ("drivers", Num(6.)),
                ("speaker_hz", Num(0.)),
                ("tasks", Num(2.)),
            ],
            "sys.hw" => vec![
                ("cpus_online", Num(2.)),
                ("cpus_total", Num(2.)),
                ("usb_present", Bool(true)),
                ("usb_connected", Num(1.)),
                ("usb_ports", Num(4.)),
                (
                    "audio_name",
                    Str(if self.pcm { "AC97 PCM" } else { "PC speaker" }.into()),
                ),
                ("ac97", Bool(self.pcm)),
                ("hda", Bool(false)),
                ("audio_rate", Num(48000.)),
            ],
            "sys.pci" => vec![
                ("count", Num(32.)),
                ("vendors", column()),
                ("classes", column()),
                ("ids", column()),
            ],
            _ => panic!("unexpected example query {name}"),
        }))
    }

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        if name == "proc.spawn" {
            self.workers
                .push(args.get_field("name").to_display_string());
            return Value::Num(42.);
        }
        assert_eq!(name, "audio.play");
        self.played.push(args.get_field("hz").as_i64());
        Value::Bool(true)
    }
}

fn stream(source: &str, machine: &mut Machine) -> (StreamingParser, Runtime, UiNode) {
    let mut parser = StreamingParser::new();
    let mut runtime = Runtime::new();
    runtime.set_streaming(true);
    for line in source.split_inclusive('\n') {
        assert!(line.len() <= 4092);
        parser.push_chunk(line).unwrap();
        let frame = runtime.evaluate(&parser.program, machine).unwrap();
        assert!(frame.new_mutations.is_empty());
    }
    parser.finish().unwrap();
    runtime.set_streaming(false);
    let p = &parser.program;
    let mut frame = runtime.evaluate(p, machine).unwrap();
    if source.starts_with("root = Window(") {
        assert!(frame.new_mutations.is_empty());
    }
    if source.contains("KernelModule") {
        assert!(matches!(
            frame.new_mutations.as_slice(),
            [KernelMutation::KernelModule { .. }]
        ));
    }
    for tick in 0..16 {
        runtime.poll_tools(p, machine, tick * 250).unwrap();
        frame = runtime.evaluate(p, machine).unwrap();
    }
    (parser, runtime, frame.root.unwrap())
}

#[test]
fn hardware_refresh_with_full_heap_history_and_pci_list_fits_the_budget() {
    let (_, _, win) = stream(
        include_str!("../../bridge/examples/inspector.oui"),
        &mut Machine::default(),
    );
    let items = win.children_arg(3);
    assert_eq!(items[0].children_arg(0)[2].display_arg(1), "17 s");
    let tabs = items[1].children_arg(0);
    assert_eq!(tabs.len(), 3);
    assert_eq!(
        tabs[0].children_arg(2)[0].children_arg(0)[0].num_arg(1),
        Some(256.)
    );
    assert_eq!(
        tabs[1].children_arg(2)[0].children_arg(0)[0].display_arg(0),
        "32 devices on the PCI bus"
    );
}

#[test]
fn synth_plays_selected_pitch_and_only_offers_waveforms_on_pcm() {
    for pcm in [true, false] {
        let mut host = Machine {
            pcm,
            ..Machine::default()
        };
        let (parser, mut runtime, win) =
            stream(include_str!("../../bridge/examples/synth.oui"), &mut host);
        let items = win.children_arg(3);
        assert_eq!(
            items[0].children_arg(0)[1].display_arg(2).contains("PCM"),
            pcm
        );
        let c4 = &items[1].children_arg(1)[0].children_arg(0)[0];
        let voices = &items[2].children_arg(1)[1];
        assert_eq!(voices.children_arg(0).len(), if pcm { 4 } else { 0 });
        runtime
            .run_actions(c4.action_arg(1).unwrap(), &parser.program, &mut host)
            .unwrap();
        let fresh = runtime
            .evaluate(&parser.program, &mut host)
            .unwrap()
            .root
            .unwrap();
        let replay = &fresh.children_arg(3)[3].children_arg(0)[0];
        runtime
            .run_actions(replay.action_arg(1).unwrap(), &parser.program, &mut host)
            .unwrap();
        assert_eq!(host.played, [262, 262]);
    }
}

#[test]
fn plasma_pause_and_reset_change_the_canvas_parameter() {
    let mut host = Machine::default();
    let (parser, mut runtime, win) =
        stream(include_str!("../../bridge/examples/plasma.oui"), &mut host);
    let controls = win.children_arg(3)[3].children_arg(0);
    for (button, speed) in [(2, 5.), (0, 0.), (3, 2.)] {
        runtime
            .run_actions(
                controls[button].action_arg(1).unwrap(),
                &parser.program,
                &mut host,
            )
            .unwrap();
        let frame = runtime
            .evaluate(&parser.program, &mut host)
            .unwrap()
            .root
            .unwrap();
        assert_eq!(frame.children_arg(3)[0].num_arg(3), Some(speed));
    }
}

#[test]
fn dashboard_refreshes_both_queries_and_only_spawns_on_run() {
    let mut host = Machine::default();
    let source = include_str!("../../bridge/examples/dashboard.oui");
    assert!(source.starts_with("root = Window("));
    let (parser, mut runtime, win) = stream(source, &mut host);
    let p = &parser.program;
    assert!(host.workers.is_empty());
    // The first fetch finishes at 250 ms. Each new fetch takes two polls.
    for name in ["sys.mem", "sys.info"] {
        assert_eq!(host.reads.iter().filter(|q| *q == name).count(), 3);
    }
    let items = win.children_arg(3);
    assert_eq!(items[4].display_arg(2), "idle");
    runtime.set_var(
        items[2].var_name_arg(1).unwrap(),
        Value::Str("sampler".into()),
    );
    runtime
        .run_actions(items[3].action_arg(1).unwrap(), p, &mut host)
        .unwrap();
    assert!(host.workers.is_empty());
    runtime.poll_tools(p, &mut host, 4000).unwrap();
    assert_eq!(host.workers, ["sampler"]);
    let frame = runtime.evaluate(p, &mut host).unwrap();
    assert_eq!(
        frame.root.unwrap().children_arg(3)[4].display_arg(2),
        "success"
    );
}
