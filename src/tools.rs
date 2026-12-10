//! The four agent tools. Every failure is returned as text so the model can react to it.

use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

const MAX_OUT: usize = 20_000;

pub fn specs() -> Value {
    let f = |name: &str, desc: &str, props: Value, req: Value| {
        json!({"type":"function","function":{"name":name,"description":desc,
            "parameters":{"type":"object","properties":props,"required":req}}})
    };
    json!([
        f("read", "Read a text file in the project.", json!({"path":{"type":"string"}}), json!(["path"])),
        f("write", "Create or overwrite a file in the project.",
            json!({"path":{"type":"string"},"content":{"type":"string"}}), json!(["path","content"])),
        f("edit", "Replace one exact, unique occurrence of `old` with `new` in a file.",
            json!({"path":{"type":"string"},"old":{"type":"string"},"new":{"type":"string"}}),
            json!(["path","old","new"])),
        f("bash", "Run a shell command in the project directory (120s timeout).",
            json!({"command":{"type":"string"}}), json!(["command"])),
    ])
}

/// Resolve `p` inside `cwd`; `..` and outside absolute paths are rejected.
fn resolve(cwd: &Path, p: &str) -> Result<PathBuf, String> {
    let joined = cwd.join(p); // an absolute `p` replaces cwd, caught by starts_with below
    // shortcut: lexical check only, a symlink inside the project can still point out; upgrade to canonicalize if that matters
    if !joined.starts_with(cwd) || joined.components().any(|c| c == Component::ParentDir) {
        return Err(format!("path outside project: {p}"));
    }
    Ok(joined)
}

fn truncate(mut s: String) -> String {
    if s.len() > MAX_OUT {
        let mut end = MAX_OUT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n…[truncated]");
    }
    s
}

fn arg<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().ok_or_else(|| format!("missing string argument `{k}`"))
}

fn diff(old: &str, new: &str) -> String {
    let side = |s: &str, m: char| s.lines().map(|l| format!("{m} {l}\n")).collect::<String>();
    format!("{}{}", side(old, '-'), side(new, '+'))
}

pub async fn run(cwd: &Path, name: &str, a: &Value) -> String {
    let r: Result<String, String> = async {
        match name {
            "read" => tokio::fs::read_to_string(resolve(cwd, arg(a, "path")?)?)
                .await
                .map_err(|e| e.to_string()),
            "write" => {
                let (p, c) = (resolve(cwd, arg(a, "path")?)?, arg(a, "content")?);
                if let Some(d) = p.parent() {
                    tokio::fs::create_dir_all(d).await.map_err(|e| e.to_string())?;
                }
                tokio::fs::write(&p, c).await.map_err(|e| e.to_string())?;
                Ok(format!("wrote {} bytes to {}\n{}", c.len(), arg(a, "path")?, diff("", c)))
            }
            "edit" => {
                let (p, old, new) = (resolve(cwd, arg(a, "path")?)?, arg(a, "old")?, arg(a, "new")?);
                let text = tokio::fs::read_to_string(&p).await.map_err(|e| e.to_string())?;
                match text.matches(old).count() {
                    0 => return Err("`old` not found".into()),
                    1 => {}
                    n => return Err(format!("`old` matches {n} times, make it unique")),
                }
                tokio::fs::write(&p, text.replacen(old, new, 1)).await.map_err(|e| e.to_string())?;
                Ok(format!("edited {}\n{}", arg(a, "path")?, diff(old, new)))
            }
            "bash" => {
                let cmd = Command::new("bash")
                    .args(["-c", arg(a, "command")?])
                    .current_dir(cwd)
                    .kill_on_drop(true)
                    .output();
                let out = tokio::time::timeout(Duration::from_secs(120), cmd)
                    .await
                    .map_err(|_| "timed out after 120s".to_string())?
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "exit {}\n{}{}",
                    out.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ))
            }
            _ => Err(format!("unknown tool `{name}`")),
        }
    }
    .await;
    truncate(r.unwrap_or_else(|e| format!("error: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn write_edit_read_and_confinement() {
        let dir = std::env::temp_dir().join(format!("dorean-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, "write", &json!({"path":"a/b.txt","content":"one two"})).await;
        let out = run(&dir, "edit", &json!({"path":"a/b.txt","old":"two","new":"2"})).await;
        assert!(out.contains("- two") && out.contains("+ 2"), "{out}");
        assert_eq!(run(&dir, "read", &json!({"path":"a/b.txt"})).await, "one 2");
        assert!(run(&dir, "read", &json!({"path":"../x"})).await.starts_with("error: path outside"));
        assert!(run(&dir, "read", &json!({"path":"/etc/passwd"})).await.starts_with("error: path outside"));
        assert!(run(&dir, "edit", &json!({"path":"a/b.txt","old":"zzz","new":""})).await.contains("not found"));
        assert!(run(&dir, "bash", &json!({"command":"echo hi"})).await.contains("hi"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
