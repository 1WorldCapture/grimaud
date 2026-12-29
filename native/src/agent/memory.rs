//! Expose only notes and skills within the current bot workspace.

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::tools::{ToolDef, text_arg};

const MAX_FILE: usize = 100_000;

pub fn definitions() -> Vec<ToolDef> {
    let path = json!({ "type": "string", "description": "相对路径，例如 notes.md 或 .agents/skills/mail/SKILL.md" });
    vec![
        ToolDef::new("memory_list", "列出你记下的笔记和技能文件。", json!({}), &[]),
        ToolDef::new("memory_read", "读取一个记忆文件。", json!({ "path": path }), &["path"]),
        ToolDef::new(
            "memory_write",
            "新建或整篇替换一个记忆文件。改已有的文件前先读一遍，别丢掉还有用的内容。",
            json!({ "path": path, "content": { "type": "string", "maxLength": MAX_FILE } }),
            &["path", "content"],
        ),
        ToolDef::new("memory_delete", "删除一个过时的记忆文件。", json!({ "path": path }), &["path"]),
    ]
}

pub fn run(root: &Path, name: &str, args: &Value) -> Result<String, String> {
    let failed = |error: std::io::Error| format!("记忆文件读写失败：{error}");
    if name == "memory_list" {
        let mut files = vec![];
        let notes = root.join("memory");
        list(&notes, &notes, &mut files).map_err(failed)?;
        list(root, &root.join("skills"), &mut files).map_err(failed)?;
        files.sort();
        return Ok(if files.is_empty() { "（还没有记忆）".into() } else { files.join("\n") });
    }
    let path = text_arg(args, "path")?;
    let file = locate(root, path)?;
    if name != "memory_write" && !file.is_file() {
        return Err(format!("没有这个文件：{path}"));
    }
    match name {
        "memory_read" => {
            let text = std::fs::read_to_string(file).map_err(failed)?;
            Ok(if text.is_empty() { "（空文件）".into() } else { text })
        }
        "memory_write" => {
            let content = text_arg(args, "content")?;
            if content.chars().count() > MAX_FILE {
                return Err("内容太长，请拆成几个文件".into());
            }
            std::fs::create_dir_all(file.parent().unwrap_or(root)).map_err(failed)?;
            std::fs::write(file, content).map_err(failed)?;
            Ok(format!("已保存 {path}"))
        }
        "memory_delete" => {
            std::fs::remove_file(file).map_err(failed)?;
            Ok(format!("已删除 {path}"))
        }
        _ => Err(format!("没有这个工具：{name}")),
    }
}

// Keep the tool interface stable without exposing AGENT.md or the session files.
fn locate(root: &Path, path: &str) -> Result<PathBuf, String> {
    let relative = Path::new(path);
    let plain = relative.components().all(|part| matches!(part, Component::Normal(_)));
    if !plain || relative.extension().is_none_or(|extension| extension != "md") {
        return Err("只能用记忆目录里的 .md 文件，例如 notes.md 或 .agents/skills/mail/SKILL.md".into());
    }
    let mut file = if relative.starts_with("skills") || relative.starts_with(".agents/skills") { root.to_owned() } else { root.join("memory") };
    if file.is_symlink() {
        return Err("不能访问符号链接".into());
    }
    for component in relative {
        file.push(component);
        if file.is_symlink() {
            return Err("不能访问符号链接".into());
        }
    }
    Ok(file)
}

fn list(root: &Path, dir: &Path, files: &mut Vec<String>) -> std::io::Result<()> {
    if dir.is_symlink() || !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            list(root, &entry.path(), files)?;
        } else if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|ext| ext == "md") {
            if let Ok(path) = entry.path().strip_prefix(root) {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_inside_its_own_folder() {
        let outer = std::env::temp_dir().join(format!("grimaud-{}", uuid::Uuid::new_v4()));
        let root = outer.join("bot");
        std::fs::create_dir_all(&outer).unwrap();
        std::fs::write(outer.join("secret.md"), "机密").unwrap();
        assert!(run(&root, "memory_list", &json!({})).unwrap().contains("还没有"));
        run(&root, "memory_write", &json!({ "path": "skills/发邮件.md", "content": "先登录" })).unwrap();
        assert_eq!(run(&root, "memory_list", &json!({})).unwrap(), "skills/发邮件.md");
        assert_eq!(run(&root, "memory_read", &json!({ "path": "skills/发邮件.md" })).unwrap(), "先登录");
        assert!(root.join("skills/发邮件.md").is_file());
        run(&root, "memory_write", &json!({ "path": "notes.md", "content": "偏好" })).unwrap();
        assert!(root.join("memory/notes.md").is_file());
        std::fs::write(root.join("AGENT.md"), "指令").unwrap();
        assert!(run(&root, "memory_read", &json!({ "path": "AGENT.md" })).is_err());
        assert_eq!(run(&root, "memory_list", &json!({})).unwrap(), "notes.md\nskills/发邮件.md");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outer, root.join("skills/link")).unwrap();
            assert!(run(&root, "memory_read", &json!({ "path": "skills/link/secret.md" })).is_err());
        }
        let absolute = outer.join("secret.md");
        for path in ["../secret.md", absolute.to_str().unwrap(), "skills/../../secret.md", "a.sh", "."] {
            let error = run(&root, "memory_read", &json!({ "path": path })).unwrap_err();
            assert!(error.contains("只能用"), "{path}");
        }
        assert!(run(&root, "memory_write", &json!({ "path": "a.md" })).is_err());
        std::fs::remove_dir_all(outer).unwrap();
    }
}
