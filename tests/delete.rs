use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::json;

#[test]
fn delete_checks_rex_before_removing_a_settled_thread() {
    let root = std::env::temp_dir().join(format!("trex-delete-{}", uuid::Uuid::new_v4()));
    let record = root.join("threads/scratch/task.json");
    let workspace = root.join("task");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::create_dir(&workspace).unwrap();
    let thread = json!({
        "project": "scratch", "slug": "task", "title": "Task", "workspace": workspace,
        "agent": "codex", "agent_session": "test", "state": "settled", "origin": "manual",
        "created_at": "", "updated_at": ""
    });
    fs::write(&record, thread.to_string()).unwrap();

    let rex = root.join("rex");
    fs::write(
        &rex,
        r#"#!/bin/sh
case "$*" in
    "ls --json") /bin/cat sessions ;;
    "kill session:task")
        echo "$2" >> kills
        if [ -f allow ]; then /bin/cp after sessions; fi ;;
    *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
    let delete = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_trex"))
            .current_dir(&root)
            .env("TREX_STATE_DIR", &root)
            .env("HOME", &root)
            .env("PATH", &root)
            .args(["delete", "scratch/task"])
            .args(args)
            .output()
            .unwrap()
    };
    let sessions = root.join("sessions");
    let kills = root.join("kills");
    let task = json!({"session_id":"session:task", "label":"scratch/task"});
    let other = json!({"session_id":"session:other", "label":"scratch/task-two"});
    fs::write(&sessions, "{}").unwrap();
    assert!(!delete(&[]).status.success());
    fs::write(
        &sessions,
        json!({"sessions":[task, {"session_id":"session:dup", "label":"scratch/task"}]})
            .to_string(),
    )
    .unwrap();
    assert!(!delete(&[]).status.success());

    fs::write(&sessions, json!({"sessions":[task, other]}).to_string()).unwrap();
    fs::write(root.join("after"), json!({"sessions":[other]}).to_string()).unwrap();
    let preview = delete(&["--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Rex session session:task"));
    assert!(!kills.exists());

    // Even a successful kill command must leave the session absent.
    let failed = delete(&[]);
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("still open"),
        "{failed:?}"
    );
    assert!(record.exists() && workspace.exists());

    fs::write(root.join("allow"), "").unwrap();
    let result = delete(&[]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(kills).unwrap(),
        "session:task\nsession:task\n"
    );
    assert!(!record.exists() && !workspace.exists());
    fs::remove_dir_all(root).unwrap();
}
