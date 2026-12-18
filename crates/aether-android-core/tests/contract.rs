use aether_android_core::{CONTROL_SCHEMA, NDK_HEADER};
#[test]
fn uniffi_accepts_control_plane() -> Result<(), Box<dyn std::error::Error>> {
    let schema = uniffi_udl::parse_udl(CONTROL_SCHEMA, "aether_android_core")?;
    assert_eq!(schema.namespace.name, "aetherdeck");
    assert!(schema.items.len() >= 26);
    Ok(())
}
#[test]
fn header_budgets_match_wire() {
    for (key, value) in [
        ("ABI_VERSION", usize::from(aether_proto::VERSION)),
        ("TOUCH_LIMIT", aether_proto::MAX_TOUCHES),
        ("KEY_FRAME", usize::from(aether_proto::KEY_FRAME)),
        ("END_OF_FRAME", usize::from(aether_proto::END_OF_FRAME)),
    ] {
        assert!(
            NDK_HEADER
                .lines()
                .any(|l| l == format!("#define AETHER_{key} {value}"))
        );
    }
}
