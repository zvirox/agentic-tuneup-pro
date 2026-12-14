/// Re-exec just this test, so concurrent tests never share mutable environment
/// or discover the developer's real rules, stores or cache directories.
fn isolated() -> bool {
    let name = std::thread::current().name().unwrap().to_owned();
    if std::env::var("ATP_TEST_CHILD").as_deref() == Ok(&name) {
        assert_eq!(std::env::var_os("HOME"), std::env::var_os("ATP_TEST_HOME"));
        return true;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    assert!(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env("ATP_TEST_CHILD", name.clone())
            .env("ATP_TEST_HOME", home)
            .env("HOME", home)
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env(
                "ATP_PROTECTED_DIRS",
                std::env::join_paths([
                    home.join(".cache/thumbnails/Keep Me"),
                    std::path::PathBuf::from("/var/cache")
                ])
                .unwrap()
            )
            .status()
            .unwrap()
            .success()
    );
    false
}
