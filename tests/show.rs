use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::json;

#[test]
fn show_restores_closed_tabs_and_focuses_existing_ones() {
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
    echo "$*" >> created
    echo '{"block_ids":["block:split"]}' ;;
  "session inspect session:test --json") /bin/cat windows ;;
  "window new -s session:test "*)
    echo "$*" >> created
    printf '{"windows":[{"label":"%s","window_id":"window:live","focused_block_id":"block:new"}]}' "$5" > windows ;;
  "block focus -s session:test "*|"window focus -s session:test "*) echo "$5" >> focused ;;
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
    fs::write(root.join("windows"), r#"{"windows":[]}"#).unwrap();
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
    assert!(show("diff").status.success());
    // The same action must honor an explicit split even with a matching
    // window still present from the previous configuration.
    let mut settings = fs::read_to_string(&config).unwrap();
    settings.push_str("split = \"right\"\nratio = 40\n");
    fs::write(&config, settings).unwrap();
    let blocks = root.join("blocks");
    fs::write(&blocks, r#"{"blocks":[]}"#).unwrap();
    assert!(show("diff").status.success());
    fs::write(
        &blocks,
        r#"{"blocks":[{"block_id":"block:live","label":"changes"}]}"#,
    )
    .unwrap();
    assert!(show("diff").status.success());
    let created = fs::read_to_string(root.join("created")).unwrap();
    let lines: Vec<_> = created.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[2].contains("--split right --ratio 40"));
    assert!(lines[2].ends_with("-- lazygit --custom-config review.yml"));
    assert!(lines[0].contains("window new -s session:test PR Review --cwd"));
    assert!(lines[0].ends_with("-- nvim -c Atlas review 42"));
    assert!(lines[1].contains("window new -s session:test changes --cwd"));
    assert!(lines[1].ends_with("-- lazygit --custom-config review.yml"));
    assert_eq!(
        fs::read_to_string(root.join("focused")).unwrap(),
        "block:new\nblock:new\nwindow:live\nblock:split\nblock:live\n"
    );
    fs::remove_dir_all(root).unwrap();
}
