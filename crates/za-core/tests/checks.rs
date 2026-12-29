use serde_json::json;
use za_core::checks::{CHECKS, from_args, valid_commit};
#[test]
fn exact_root_commands_only() {
    for c in CHECKS {
        assert_eq!(
            from_args(&json!({"cmd":c.command,"cwd":".","timeout":8})),
            Some(*c)
        );
    }
    for args in [
        json!({"cmd":"npm test && echo ok"}),
        json!({"cmd":"cargo test","cwd":"child"}),
        json!({"cmd":"cargo test","env":{}}),
        json!({"cmd":"cargo test\n"}),
    ] {
        assert!(from_args(&args).is_none());
    }
    assert!(!valid_commit(&"0".repeat(40)));
    assert!(!valid_commit(&format!("{}\n", "a".repeat(39))));
}
