use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::{json, Value};

#[test]
fn resume_only_when_the_agent_is_gone() {
    let root = std::env::temp_dir().join(format!("trex-reopen-{}", uuid::Uuid::new_v4()));
    let record = root.join("threads/scratch/task.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let thread = json!({
        "project":"scratch", "slug":"task", "title":"Task", "workspace":root,
        "agent":"claude", "agent_session":"conversation", "state":"working",
        "origin":"manual", "created_at":"", "updated_at":"",
        "rex_session":"session:task", "agent_block":"block:old", "opened_tabs":["diff"]
    });
    let rex = root.join("rex");
    fs::write(&rex, r#"#!/bin/sh
case "$*" in
    "ls --json") echo '{"sessions":[{"session_id":"session:task","label":"scratch/task"}]}' ;;
    "block ls -s session:task --json")
        case "$MODE" in
            missing) echo '{"blocks":[]}' ;;
            offline) exit 1 ;;
            *) echo '{"blocks":[{"block_id":"block:old"}]}' ;;
        esac ;;
    *program_status) echo '{"records":[]}' ;;
    *process) echo '{"foreground":{"name":"'"$MODE"'"},"ancestors":[{"name":"login"}]}' ;;
    "window new -s session:task Task "*" agent scratch/task") echo started >> starts ;;
    "session inspect session:task --json")
        echo '{"windows":[{"label":"Task","focused_block_id":"block:new"}]}' ;;
    "block focus -s session:task block:new") echo focused >> starts ;;
    *) exit 1 ;;
esac
"#).unwrap();
    fs::set_permissions(&rex, fs::Permissions::from_mode(0o755)).unwrap();
    for mode in ["offline", "claude", "nvim", "fish", "missing"] {
        fs::write(&record, thread.to_string()).unwrap();
        fs::write(root.join("starts"), "").unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_trex"))
            .current_dir(&root)
            .env("TREX_STATE_DIR", &root)
            .env("HOME", &root)
            .env("PATH", &root)
            .env("MODE", mode)
            .args(["reopen", "scratch/task"])
            .output().unwrap();
        assert_eq!(result.status.success(), mode != "offline", "{mode}: {result:?}");
        let saved: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        let starts = fs::read_to_string(root.join("starts")).unwrap();
        if matches!(mode, "fish" | "missing") {
            assert_eq!(starts, "started\nfocused\n");
            assert_eq!(saved["agent_block"], "block:new");
            assert_eq!(saved["state"], "attn");
            assert_eq!(saved["agent_session"], "conversation");
            assert_eq!(saved["opened_tabs"], json!(["diff"]));
        } else {
            assert!(starts.is_empty());
            assert_eq!(saved, thread);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
