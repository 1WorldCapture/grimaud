use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn run(data: &Path, id: &str, success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_install-x")).args([id, "--data"]).arg(data).output().unwrap();
    assert_eq!(result.status.success(), success, "{result:?}");
    String::from_utf8(if success { result.stdout } else { result.stderr }).unwrap()
}

fn setup() -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    let apps = json!([
        {"id":"social","name":"X","kind":"web","url":"https://x.com/home","allowedHosts":[]},
        {"id":"other","name":"X","kind":"web","url":"https://x.com.example.org/"},
        {"id":"desk","name":"X","kind":"desktop"}
    ]);
    fs::write(data.path().join("apps.json"), apps.to_string()).unwrap();
    for id in ["social", "main", "other", "desk"] {
        fs::create_dir_all(data.path().join("bots").join(id).join("skills")).unwrap();
    }
    data
}

#[test]
fn only_targets_existing_x_bots() {
    let data = setup();
    let root = data.path();
    assert_eq!(run(root, "--list", true), "social  X\n");
    for id in ["main", "other", "desk", "missing", "../social", "SOCIAL"] {
        assert!(run(root, id, false).contains("核对应用 ID"));
    }
    let apps = root.join("apps.json");
    let mut items: Vec<Value> = serde_json::from_slice(&fs::read(&apps).unwrap()).unwrap();
    items[1]["id"] = json!("SOCIAL");
    fs::write(apps, serde_json::to_vec(&items).unwrap()).unwrap();
    assert!(run(root, "social", false).contains("核对应用 ID"));
}

#[test]
fn checks_conflicts_and_size_before_writing() {
    let data = setup();
    let root = data.path();
    let bot = root.join("bots/social");
    let conflict = bot.join("skills/x-publish.md");
    fs::write(&conflict, "保留原文").unwrap();
    assert!(run(root, "social", false).contains("已有不同的文件"));
    assert_eq!(fs::read_to_string(&conflict).unwrap(), "保留原文");
    fs::remove_file(&conflict).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("apps.json"), &conflict).unwrap();
        assert!(run(root, "social", false).contains("已有不同的文件"));
        fs::remove_file(&conflict).unwrap();
    }
    fs::create_dir(bot.join("skills/large")).unwrap();
    fs::write(bot.join("skills/large/SKILL.md"), vec![b'a'; 64 * 1024]).unwrap();
    assert!(run(root, "social", false).contains("64 KiB"));
    assert!(!bot.join("AGENT.md").exists());
    assert_eq!(fs::read_dir(bot.join("skills")).unwrap().count(), 1);
}

#[test]
fn installs_manifest_once_preserving_personal_data() {
    let data = setup();
    let root = data.path();
    let bot = root.join("bots/social");
    let apps = fs::read(root.join("apps.json")).unwrap();
    fs::write(bot.join("skills/personal.md"), "个人技能").unwrap();
    fs::write(bot.join("transcript.json"), "[]").unwrap();
    run(root, "social", true);
    run(root, "social", true);

    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/x");
    let manifest: Value = serde_json::from_slice(&fs::read(package.join("manifest.json")).unwrap()).unwrap();
    let skills = manifest["skills"].as_array().unwrap();
    assert_eq!(fs::read_dir(bot.join("skills")).unwrap().count(), skills.len() + 1);
    for file in skills.iter().chain([&manifest["instructions"]]) {
        let path = file.as_str().unwrap();
        assert_eq!(fs::read(bot.join(path)).unwrap(), fs::read(package.join(path)).unwrap());
    }
    assert_eq!(fs::read_to_string(bot.join("skills/personal.md")).unwrap(), "个人技能");
    assert_eq!(fs::read_to_string(bot.join("transcript.json")).unwrap(), "[]");
    assert_eq!(fs::read(root.join("apps.json")).unwrap(), apps);
    for id in ["main", "other", "desk"] {
        assert_eq!(fs::read_dir(root.join("bots").join(id)).unwrap().count(), 1);
    }
}
