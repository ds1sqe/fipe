use super::*;

#[test]
fn a_host_module_named_main_keeps_its_own_source_beside_the_entry() {
    let mut files = Files::default();
    files.push_origin(Origin::This, None, "entry".into());
    files.push_origin(Origin::Host("main".into()), None, "host".into());
    let tables = Tables {
        namespaces: vec!["main".into(), "main".into()],
        entry_namespace: Some(0),
        ..Tables::default()
    };
    files.install(&tables);
    assert_eq!(files.site(&tables, 0).unwrap().text, "entry");
    assert_eq!(files.site(&tables, 1).unwrap().text, "host");
}
