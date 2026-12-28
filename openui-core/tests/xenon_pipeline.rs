extern crate alloc;
#[path = "../../kernel/src/arch/xenon/user/command.rs"]
mod command;
use command::*;

#[test]
fn quoted_program_arguments_and_pipeline_modes() {
    let p = parse(r#"say "a | b &" |upper| copy &"#).unwrap();
    assert!(p.background);
    assert_eq!(p.stages, [("say", "a | b &"), ("upper", "-"), ("copy", "")]);
    let p = parse("upper | save My Notes.txt").unwrap();
    assert!(!p.background);
    assert_eq!(p.stages, [("upper", ""), ("save", "My Notes.txt")]);
    assert_eq!(parse("show \"x & y\"").unwrap().stages, [("show", "x & y")]);
}
#[test]
fn invalid_stages_are_rejected_before_launch() {
    for s in [
        "",
        "save | copy",
        "say a || upper",
        "say a |",
        "upper & upper",
        "say a | count 5",
        "copy | rm file",
        "show a &",
        "copy | save x &",
        "copy|copy|copy|copy|copy|copy|copy",
        "save \"\"",
        "say \"a | b",
        "say a\0b",
        "copy | say x",
        "copy | show x",
    ] {
        assert!(parse(s).is_err(), "{s}");
    }
}
