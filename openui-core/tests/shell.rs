extern crate alloc;
#[path = "../../userspace/sh/parse.rs"]
mod parse;
#[path = "../../userspace/sh/protocol.rs"]
#[allow(dead_code)]
mod protocol;

#[test]
fn bounded_terminal_job() {
    let c = parse::parse("echo '' x | cat > result &").unwrap();
    assert_eq!(c.stages[0], ["echo", "", "x"]);
    assert_eq!(c.output.as_deref(), Some("result"));
    assert!(c.background);
    let b = [1, 7, 0, 0, 0, 8, 0, 0, 0];
    assert_eq!(protocol::job(&b), Some((true, vec![7, 8])));
    for bad in [
        &[1, 7, 0, 0, 0, 7, 0, 0, 0][..],
        &[2, 7, 0, 0, 0],
        &[0, 0, 0, 0, 0],
        &[0; 69],
        &[1, 0, 0, 1, 1, 0],
        &[0, 0, 0, 9],
        &[0, 129],
        &b[..b.len() - 1],
    ] {
        assert!(protocol::job(bad).is_none());
    }
}
