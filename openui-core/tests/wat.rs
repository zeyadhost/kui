use openui_core::wat::*;

#[test]
fn exactly_one_directory_and_no_secret_paths() {
    assert_eq!(
        directory("cd /home/sketch", "/").as_deref(),
        Some("/home/sketch")
    );
    assert_eq!(
        directory("ls sketch", "/tmp").as_deref(),
        Some("/tmp/sketch")
    );
    for line in [
        "cd /home/../etc",
        "ls /tmp/",
        "cd /home/.kui-keys",
        "cd /home/a;ls",
        "ls /home/sk-test",
        "cd /home/gateway",
        "cd /home/monid.env",
        "ls /home/a > x",
        "ls /tmp/a/b",
        "cd /tmp/a&",
        "cd /tmp/a\n",
        "cd /tmp/a | ls",
        "cat /home/test",
    ] {
        assert!(directory(line, "/").is_none());
    }
    assert_eq!(correction("pdw"), Some("pwd"));
    assert_eq!(correction("pdw > x"), None);
}

#[test]
fn model_receives_only_fixed_facts() {
    let f = Facts::new(
        "cat /home/.kui-keys/nebius",
        13,
        "private data\ncat: sensitive: Permission denied\n",
    );
    assert_eq!(
        f.prompt(Fix::Explain),
        "Command family: cat\nExit: 13\nDiagnostic: Permission denied\nWat action: none"
    );
    assert_eq!(
        Facts::new("unrecognized", 1, "arbitrary output").diagnostic,
        "Output withheld"
    );
}

#[test]
fn guarded_stream_checks_every_edge() {
    let mut c = Card::default();
    for line in [
        "root = Screen([card])",
        "card = FixCard(\"Missing\",\"Folder absent\",[tip],[button])",
        "tip = Text(\"Make the folder\")",
        "button = ActionButton(@Run(change))",
    ] {
        assert!(c.push(line, Fix::Create).is_some(), "{line}");
        assert!(!c.complete(Fix::Create));
    }
    assert!(c
        .push("change = Mutation(\"mkdir_and_rerun\")", Fix::Create)
        .is_some());
    assert!(c.complete(Fix::Create));
    assert!(c.push("root = Screen([card])", Fix::Create).is_none());
    for s in [
        "change = Mutation(\"command_rerun\")",
        "change = Mutation(\"mkdir_and_rerun\",\"evil\")",
        "root = KernelPatch([])",
        "tip = Text(Query(\"sys.mem\"))",
        "button = ActionButton(@Run(other))",
        "button = ActionButton(@Run(change, 1))",
        "tip = Text(\"x\") junk",
        "tip = Text(\"x\\nY\")",
        "root = Screen([card, card])",
        "root = Screen([card]",
        "card = FixCard(\"a\",\"b\",[tip],[])",
    ] {
        assert!(Card::default().push(s, Fix::Create).is_none(), "{s}");
    }
    assert!(Card::default()
        .push(&" ".repeat(385), Fix::Explain)
        .is_none());
}
#[test]
fn samples_use_the_same_guard() {
    for fix in [Fix::Create, Fix::Retry, Fix::Correct, Fix::Explain] {
        for cmd in ["tcc", "ls", "jobs", "other"] {
            let c = sample(fix, &Facts::new(cmd, 1, ""));
            assert!(c.complete(fix));
            assert!(!c.title.is_empty() && !c.tip.is_empty() && !c.why.is_empty());
        }
    }
}

#[test]
fn copy_never_calls_a_command_safe() {
    for fix in [Fix::Create, Fix::Retry, Fix::Correct, Fix::Explain] {
        for cmd in ["tcc", "ls", "jobs", "other", "cd"] {
            let facts = Facts::new(cmd, 1, "arbitrary output");
            let c = sample(fix, &facts);
            let copy = format!("{} {} {} {}", c.title, c.why, c.tip, facts.prompt(fix));
            assert!(!copy.to_ascii_lowercase().contains("safe"), "{copy}");
        }
    }
}
