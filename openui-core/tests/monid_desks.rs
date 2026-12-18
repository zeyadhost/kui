#[path = "../../kernel/src/os/desk_snapshot.rs"]
mod desk_snapshot;
#[path = "../../kernel/src/os/desk_view.rs"]
mod desk_view;
use desk_snapshot::{sample, Tool};
use desk_view::{program, View};
use openui_core::{KernelHost, Runtime, StreamingParser, Value};

#[test]
fn private_windows_render_from_sampled_snapshots() {
    for tool in [Tool::Weather, Tool::Issues, Tool::Search, Tool::Answers] {
        assert!(tool.flag().starts_with("--"));
        let mut parser = StreamingParser::new();
        parser.push_chunk(program(tool)).unwrap();
        parser.finish().unwrap();
        let snapshot = sample(tool);
        let mut runtime = Runtime::sampled();
        for index in 0..snapshot.rows.len() {
            let mut view = View {
                snapshot: &snapshot,
                index,
                selected: 1,
            };
            let result = runtime.evaluate(&parser.program, &mut view).unwrap();
            assert_eq!(result.root.unwrap().kind, "Window");
            assert!(result.new_mutations.is_empty());
            assert!(view.query("sys.logs", &Value::Null).is_none());
        }
    }
}

#[test]
fn forecast_filters_recompute_without_network() {
    let snapshot = sample(Tool::Weather);
    let mut view = View {
        snapshot: &snapshot,
        index: 0,
        selected: 0,
    };
    for (heat, expected) in [(30, "2026-12-18"), (24, "2026-12-20"), (15, "No day")] {
        let args = Value::object_from(vec![
            ("rain", Value::Num(40.)),
            ("heat", Value::Num(heat as f64)),
        ]);
        assert!(view
            .query("desk.snapshot", &args)
            .unwrap()
            .get_field("pick")
            .as_str()
            .unwrap()
            .contains(expected));
    }
}
