//! Claude Code hooks, from inside the app: say whether the machine tmux runs
//! on has them, and install them when the user says yes. The app never
//! installs them unasked. Doing it again changes nothing: earlier ravelall
//! entries are replaced, everything else in the settings file is kept.
//!
//! Everything goes through small shell commands, so the same code serves
//! this computer and a machine reached over SSH. `hooks/install.mjs` does
//! the same from a terminal.

use std::io::Write;
use std::process::Stdio;

use serde::Serialize;
use serde_json::{Map, Value};
use tauri::State;

use crate::pty::PtyState;
use crate::target::{quote, Target};

const SCRIPT: &str = include_str!("../../hooks/ravelall-hook.sh");
const EXAMPLE: &str = include_str!("../../hooks/claude-settings.example.json");
const PLACEHOLDER: &str = "/ABSOLUTE/PATH/TO/ravelall/hooks/ravelall-hook.sh";

/// What the window shows before asking.
#[derive(Serialize)]
pub struct HooksStatus {
    /// Every hook the app needs is there already.
    installed: bool,
    /// The machine: empty for this computer.
    host: String,
    /// The settings file that would change.
    settings: String,
    /// Where the hook script would go.
    script: String,
    /// How many events get a hook.
    events: usize,
    /// How many earlier ravelall entries would be replaced.
    replaces: usize,
    /// The settings file exists, so a backup would be kept beside it.
    backup: bool,
}

/// Run a shell command on the target, with `input` on its stdin.
fn run(target: &Target, script: &str, input: &str) -> Result<String, String> {
    let mut child = target
        .shell_command(script)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The command of a hook entry, when it runs our script (under its current
/// name or the project's earlier one).
fn our_command(hook: &Value) -> Option<&str> {
    let command = hook.get("command")?.as_str()?;
    (command.contains("ravelall-hook.sh") || command.contains("stariie-hook.sh")).then_some(command)
}

fn is_ours(group: &Value) -> bool {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hooks| hooks.iter().any(|h| our_command(h).is_some()))
}

/// (matcher, argument to the script) of every hook of ours in a group list.
fn signatures(groups: &Value) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for group in groups.as_array().into_iter().flatten() {
        let matcher = group.get("matcher").and_then(Value::as_str).unwrap_or("");
        for hook in group.get("hooks").and_then(Value::as_array).into_iter().flatten() {
            if let Some(command) = our_command(hook) {
                let argument = command.rsplit(' ').next().unwrap_or("");
                found.push((matcher.to_string(), argument.to_string()));
            }
        }
    }
    found.sort();
    found
}

struct Plan {
    status: HooksStatus,
    /// The settings file's new text.
    after: String,
}

/// Read the target's settings and work out what installing would change.
fn plan(target: &Target) -> Result<Plan, String> {
    if cfg!(not(unix)) && !target.is_remote() {
        return Err("installing hooks from the app is not available on this system yet".into());
    }
    let home = run(target, "printf %s \"$HOME\"", "")?;
    if home.is_empty() {
        return Err("could not find the home folder".into());
    }
    let settings_path = format!("{home}/.claude/settings.json");
    let script_path = format!("{home}/.local/share/ravelall/ravelall-hook.sh");
    let before = run(
        target,
        &format!("cat {} 2>/dev/null || true", quote(&settings_path)),
        "",
    )?;
    let mut settings: Value = if before.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(&before).map_err(|e| format!("{settings_path} is not valid JSON: {e}"))?
    };
    let example: Value = serde_json::from_str(&EXAMPLE.replace(PLACEHOLDER, &script_path))
        .map_err(|e| e.to_string())?;
    let wanted = example
        .get("hooks")
        .and_then(Value::as_object)
        .ok_or("the hook list is missing")?;

    let root = settings
        .as_object_mut()
        .ok_or_else(|| format!("{settings_path} does not hold an object"))?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("\"hooks\" in the settings is not an object")?;

    // Installed already: every hook the app needs is there, whatever the
    // folder its script is in (the terminal installer points at the repo).
    let installed = wanted
        .iter()
        .all(|(event, groups)| hooks.get(event).map(signatures) == Some(signatures(groups)));

    let mut replaces = 0;
    for groups in hooks.values_mut() {
        if let Some(list) = groups.as_array_mut() {
            let before = list.len();
            list.retain(|group| !is_ours(group));
            replaces += before - list.len();
        }
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|list| !list.is_empty()));
    for (event, groups) in wanted {
        let list = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("\"{event}\" in the settings is not a list"))?;
        list.extend(groups.as_array().cloned().unwrap_or_default());
    }
    let after = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())? + "\n";

    Ok(Plan {
        status: HooksStatus {
            installed,
            host: target.label(),
            settings: settings_path,
            script: script_path,
            events: wanted.len(),
            replaces,
            backup: !before.trim().is_empty(),
        },
        after,
    })
}

/// Whether the machine tmux runs on has the hooks, and what installing them
/// would change. Changes nothing.
#[tauri::command]
pub fn hooks_status(state: State<'_, PtyState>) -> Result<HooksStatus, String> {
    Ok(plan(&state.target())?.status)
}

/// Install the hooks. Called only after the user said yes in the window.
#[tauri::command]
pub fn hooks_install(state: State<'_, PtyState>) -> Result<HooksStatus, String> {
    install(&state.target())
}

fn install(target: &Target) -> Result<HooksStatus, String> {
    let Plan { mut status, after } = plan(target)?;
    if status.installed {
        return Ok(status);
    }
    let script_dir = status.script.rsplit_once('/').map_or("", |(dir, _)| dir);
    run(
        target,
        &format!(
            "mkdir -p {dir} && cat > {file} && chmod +x {file}",
            dir = quote(script_dir),
            file = quote(&status.script)
        ),
        SCRIPT,
    )?;
    let settings_dir = status.settings.rsplit_once('/').map_or("", |(dir, _)| dir);
    let backup = if status.backup {
        format!(
            "cp {} {} && ",
            quote(&status.settings),
            quote(&format!("{}.ravelall-backup", status.settings))
        )
    } else {
        String::new()
    };
    run(
        target,
        &format!(
            "mkdir -p {} && {backup}cat > {}",
            quote(settings_dir),
            quote(&status.settings)
        ),
        &after,
    )?;
    status.installed = true;
    Ok(status)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Installs into a scratch home folder: other settings survive in their
    /// order, a second install changes nothing, and hooks put there by the
    /// terminal installer (script in another folder) count as installed.
    #[test]
    fn install_is_repeatable() {
        let home = std::env::temp_dir().join(format!("ravelall-hooks-test-{}", std::process::id()));
        let claude = home.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        let settings = claude.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"zeta": 1, "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo mine"}]},
               {"hooks": [{"type": "command", "command": "/old/stariie-hook.sh idle"}]}]}, "alpha": 2}"#,
        )
        .unwrap();
        // Only this test reads HOME, through the shell commands it starts.
        unsafe { std::env::set_var("HOME", &home) };
        let target = Target::Local;

        let first = plan(&target).unwrap().status;
        assert!(!first.installed);
        assert_eq!(first.replaces, 1);
        assert!(first.backup);

        assert!(install(&target).unwrap().installed);
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("echo mine") && !text.contains("stariie"));
        assert!(text.find("\"zeta\"").unwrap() < text.find("\"alpha\"").unwrap());
        assert!(claude.join("settings.json.ravelall-backup").is_file());
        assert!(home.join(".local/share/ravelall/ravelall-hook.sh").is_file());

        let second = plan(&target).unwrap();
        assert!(second.status.installed);
        assert_eq!(second.after, text);
        install(&target).unwrap();
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), text);

        // The same hooks with the script somewhere else.
        std::fs::write(&settings, text.replace(&first.script, "/repo/hooks/ravelall-hook.sh")).unwrap();
        assert!(plan(&target).unwrap().status.installed);

        std::fs::remove_dir_all(&home).unwrap();
    }
}
