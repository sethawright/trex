use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::json;

#[test]
fn show_restores_closed_splits_and_focuses_existing_ones() {
    let root = std::env::temp_dir().join(format!("trex-show-{}", uuid::Uuid::new_v4()));
    let record = root.join("threads/api/task.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let mut thread = json!({
        "project": "api", "slug": "task", "title": "Task", "workspace": root,
        "agent": "codex", "agent_session": "test", "state": "attn", "origin": "manual",
        "created_at": "", "updated_at": "", "rex_session":"session:test",
        "agent_block":"block:agent", "opened_tabs":["PR Review"]
    });
    fs::write(&record, thread.to_string()).unwrap();
    let config = root.join("config.toml");
    fs::write(
        &config,
        r#"
        [[defaults.tabs]]
        name = "PR Review"
        when = "pr"
        command = ["nvim", "-c", "Atlas review {pr}"]

        [[defaults.tabs]]
        name = "changes"
        when = "changed"
        split = "below"
        ratio = 40
        command = ["lazygit", "--custom-config", "review.yml"]
    "#,
    )
    .unwrap();
    let rex = root.join("rex");
    fs::write(
        &rex,
        r#"#!/bin/sh
case "$*" in
  "block ls -s session:test --json") /bin/cat blocks ;;
  "split -s session:test -b block:agent "*)
    echo "$*" >> splits
    echo '{"block_ids":["block:new"]}' ;;
  "block focus -s session:test "*) echo "$5" >> focused ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
    let show = |view| {
        Command::new(env!("CARGO_BIN_EXE_trex"))
            .current_dir(&root)
            .env("TREX_STATE_DIR", &root)
            .env("TREX_CONFIG", &config)
            .env("PATH", &root)
            .args(["show", view, "--session", "session:test"])
            .output()
            .unwrap()
    };
    let blocks = root.join("blocks");
    fs::write(&blocks, r#"{"blocks":[]}"#).unwrap();
    let missing = show("pr-review");
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("pull request"));
    thread["pr"] =
        json!({"number":42, "url":"https://github.com/example/api/pull/42", "state":"OPEN"});
    fs::write(&record, thread.to_string()).unwrap();
    for view in ["pr-review", "diff"] {
        let result = show(view);
        assert!(result.status.success(), "{result:?}");
    }
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(saved["opened_tabs"], json!(["PR Review", "changes"]));
    fs::write(
        blocks,
        r#"{"blocks":[{"block_id":"block:live","label":"changes"}]}"#,
    )
    .unwrap();
    assert!(show("diff").status.success());
    let splits = fs::read_to_string(root.join("splits")).unwrap();
    let lines: Vec<_> = splits.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("--split right --ratio 50"));
    assert!(lines[0].ends_with("-- nvim -c Atlas review 42"));
    assert!(lines[1].contains("--split below --ratio 40"));
    assert!(lines[1].ends_with("-- lazygit --custom-config review.yml"));
    assert_eq!(
        fs::read_to_string(root.join("focused")).unwrap(),
        "block:new\nblock:new\nblock:live\n"
    );
    fs::remove_dir_all(root).unwrap();
}
