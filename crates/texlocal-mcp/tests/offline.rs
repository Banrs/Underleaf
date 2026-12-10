//! The helper answers for the app from `offline.json` while the app can't be reached, so it must say what the app
//! says.

#[test]
fn the_helpers_answers_for_a_closed_app_are_the_apps_own() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/offline.json");
    let now = serde_json::to_string_pretty(&texlocal_mcp::offline()).unwrap() + "\n";
    if std::env::var_os("TEXLOCAL_WRITE_OFFLINE").is_some() {
        std::fs::write(path, &now).unwrap();
    }
    let kept = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        kept == now,
        "offline.json is stale: run TEXLOCAL_WRITE_OFFLINE=1 cargo test -p texlocal-mcp --test offline"
    );
}
