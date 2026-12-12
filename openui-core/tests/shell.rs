extern crate alloc;
#[path = "../../userspace/sh/parse.rs"]
mod parse;
#[path = "../../userspace/sh/protocol.rs"]
#[allow(dead_code)]
mod protocol;

#[test]
fn bounded_launch_request() {
    let b = parse::parse("echo '' x | cat > result &").unwrap().encode();
    let c = protocol::Command::decode(&b).unwrap();
    assert_eq!(c.stages[0], ["echo", "", "x"]);
    assert_eq!(c.output.as_deref(), Some("result"));
    assert!(c.background);
    for bad in [
        &[0, 0, 0, 1, 0][..],
        &[1, 0, 0, 1, 1, 0],
        &[0, 0, 0, 9],
        &[0, 129],
        &b[..b.len() - 1],
    ] {
        assert!(protocol::Command::decode(bad).is_none());
    }
}
