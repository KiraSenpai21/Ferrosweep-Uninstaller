//! Parsing of the uninstall command lines that installers register.

use crate::model::InstalledApp;

/// A program and the raw argument string to pass to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: String,
}

/// Expand `%VAR%` references using `lookup`. Unknown variables are kept as is.
pub fn expand_env_with(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 && !after[..end].contains(char::is_whitespace) => {
                let name = &after[..end];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn expand_env(s: &str) -> String {
    expand_env_with(s, |name| std::env::var(name).ok())
}

/// Split a Windows command line into the program and its arguments.
/// Handles quoted paths and unquoted paths that contain spaces
/// (`C:\Program Files\Foo\uninst.exe /S`).
pub fn parse(command_line: &str) -> Option<Command> {
    let s = command_line.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(Command {
            program: rest[..end].to_string(),
            args: rest[end + 1..].trim().to_string(),
        });
    }
    // An unquoted path may contain spaces: it ends after the first
    // executable file extension that is followed by a space or the end.
    const EXTENSIONS: &[&str] = &[
        ".exe", ".sys", ".dll", ".com", ".bat", ".cmd", ".scr", ".cpl", ".ocx", ".msc",
    ];
    let lower = s.to_ascii_lowercase();
    for (i, _) in lower.match_indices('.') {
        for ext in EXTENSIONS {
            let end = i + ext.len();
            if lower[i..].starts_with(ext)
                && lower[end..].chars().next().is_none_or(char::is_whitespace)
            {
                return Some(Command {
                    program: s[..end].to_string(),
                    args: s[end..].trim().to_string(),
                });
            }
        }
    }
    match s.split_once(char::is_whitespace) {
        Some((p, a)) => Some(Command {
            program: p.to_string(),
            args: a.trim().to_string(),
        }),
        None => Some(Command {
            program: s.to_string(),
            args: String::new(),
        }),
    }
}

/// The file a registered command runs: a shell `open` command, a COM server
/// path or a service's `ImagePath`. Handles quotes, `%VARS%`, the `\\??\\`
/// prefix of driver paths and paths relative to the Windows folder
/// (`system32\\drivers\\x.sys`). `system_root` is the Windows folder.
pub fn target_file(command: &str, system_root: Option<&str>) -> Option<String> {
    let command = command.trim();
    let command = command.strip_prefix(r"\??\").unwrap_or(command);
    let program = expand_env(&parse(command)?.program);
    let program = program
        .strip_prefix(r"\??\")
        .unwrap_or(&program)
        .to_string();
    let lower = program.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix(r"\systemroot\") {
        let root = system_root?.trim_end_matches('\\');
        return Some(format!(
            r"{root}\{}",
            &program[program.len() - rest.len()..]
        ));
    }
    let absolute = program.starts_with('\\') || program.as_bytes().get(1) == Some(&b':');
    if absolute {
        return Some(program);
    }
    let root = system_root?.trim_end_matches('\\');
    if lower.starts_with(r"system32\") || lower.starts_with(r"syswow64\") {
        return Some(format!(r"{root}\{program}"));
    }
    None
}

fn is_msiexec(program: &str) -> bool {
    let file = program
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    file == "msiexec" || file == "msiexec.exe"
}

fn looks_like_guid(s: &str) -> bool {
    s.len() == 38 && s.starts_with('{') && s.ends_with('}')
}

/// Work out the command that removes `app`.
///
/// MSI entries often register `MsiExec.exe /I{GUID}` (which opens the
/// "modify" dialog), so that is rewritten to `/X{GUID}`.
pub fn uninstall_command(app: &InstalledApp, quiet: bool) -> Option<Command> {
    // Store apps are removed by Windows itself (silently, always).
    if let Some(pkg) = &app.store {
        return crate::store::remove_command(pkg);
    }
    if quiet {
        if let Some(q) = app.quiet_uninstall_string.as_deref().and_then(parse) {
            return Some(expand(q));
        }
    }
    let mut cmd = match app.uninstall_string.as_deref().and_then(parse) {
        Some(c) => c,
        None if app.is_msi && looks_like_guid(&app.id) => Command {
            program: "msiexec.exe".into(),
            args: format!("/X{}", app.id),
        },
        None => return None,
    };
    if is_msiexec(&cmd.program) {
        cmd.args = rewrite_msi_install_flag(&cmd.args);
        if quiet {
            let lower = cmd.args.to_ascii_lowercase();
            if !lower.contains("/q") {
                cmd.args.push_str(" /qn");
            }
            if !lower.contains("/norestart") {
                cmd.args.push_str(" /norestart");
            }
        }
    }
    Some(expand(cmd))
}

fn rewrite_msi_install_flag(args: &str) -> String {
    let mut out = String::with_capacity(args.len());
    let bytes: Vec<char> = args.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == '/' && i + 1 < bytes.len() && bytes[i + 1].eq_ignore_ascii_case(&'i') {
            let next = bytes.get(i + 2).copied();
            if matches!(next, None | Some('{') | Some(' ')) {
                out.push_str("/X");
                i += 2;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn expand(c: Command) -> Command {
    Command {
        program: expand_env(&c.program),
        args: expand_env(&c.args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_program() {
        let c = parse(r#""C:\Program Files\Foo\unins000.exe" /SILENT"#).unwrap();
        assert_eq!(c.program, r"C:\Program Files\Foo\unins000.exe");
        assert_eq!(c.args, "/SILENT");
    }

    #[test]
    fn parses_unquoted_program_with_spaces() {
        let c = parse(r"C:\Program Files\My App\uninstall.exe /S /x").unwrap();
        assert_eq!(c.program, r"C:\Program Files\My App\uninstall.exe");
        assert_eq!(c.args, "/S /x");
        let c = parse(r"C:\Tools\foo.exe.bak\real.exe").unwrap();
        assert_eq!(c.program, r"C:\Tools\foo.exe.bak\real.exe");
        assert_eq!(c.args, "");
    }

    #[test]
    fn parses_bare_program() {
        let c = parse("rundll32 shell32.dll,Foo").unwrap();
        assert_eq!(c.program, "rundll32");
        assert_eq!(c.args, "shell32.dll,Foo");
        assert!(parse("   ").is_none());
    }

    #[test]
    fn expands_environment_variables() {
        let lookup = |n: &str| (n == "ProgramFiles").then(|| r"C:\Program Files".to_string());
        assert_eq!(
            expand_env_with(r"%ProgramFiles%\Foo", lookup),
            r"C:\Program Files\Foo"
        );
        assert_eq!(
            expand_env_with("100% sure %Nope%", lookup),
            "100% sure %Nope%"
        );
    }

    #[test]
    fn finds_the_file_a_command_runs() {
        let root = Some(r"C:\Windows");
        let t = |c: &str| target_file(c, root);
        assert_eq!(
            t(r#""C:\Program Files\W\w.exe" "%1""#).as_deref(),
            Some(r"C:\Program Files\W\w.exe")
        );
        assert_eq!(
            t(r"C:\Program Files\W\svc.exe -k run").as_deref(),
            Some(r"C:\Program Files\W\svc.exe")
        );
        assert_eq!(
            t(r"\??\C:\Program Files\W\drv.sys").as_deref(),
            Some(r"C:\Program Files\W\drv.sys")
        );
        assert_eq!(
            t(r"system32\drivers\w.sys").as_deref(),
            Some(r"C:\Windows\system32\drivers\w.sys")
        );
        assert_eq!(
            t(r"\SystemRoot\System32\drivers\w.sys").as_deref(),
            Some(r"C:\Windows\System32\drivers\w.sys")
        );
        assert_eq!(t("svchost.exe -k netsvcs"), None);
        assert_eq!(t("  "), None);
    }

    #[test]
    fn msi_install_flag_becomes_uninstall() {
        let mut app = InstalledApp::manual("Thing", None, None);
        app.id = "{12345678-1234-1234-1234-123456789ABC}".into();
        app.uninstall_string = Some(format!("MsiExec.exe /I{}", app.id));
        let c = uninstall_command(&app, false).unwrap();
        assert_eq!(c.args, format!("/X{}", app.id));
        let c = uninstall_command(&app, true).unwrap();
        assert_eq!(c.args, format!("/X{} /qn /norestart", app.id));
    }

    #[test]
    fn msi_without_uninstall_string_uses_product_code() {
        let mut app = InstalledApp::manual("Thing", None, None);
        app.id = "{12345678-1234-1234-1234-123456789ABC}".into();
        app.is_msi = true;
        let c = uninstall_command(&app, false).unwrap();
        assert_eq!(c.program, "msiexec.exe");
        assert_eq!(c.args, format!("/X{}", app.id));
    }

    #[test]
    fn prefers_quiet_string_when_asked() {
        let mut app = InstalledApp::manual("Thing", None, None);
        app.uninstall_string = Some(r#""C:\a\u.exe""#.into());
        app.quiet_uninstall_string = Some(r#""C:\a\u.exe" /S"#.into());
        assert_eq!(uninstall_command(&app, true).unwrap().args, "/S");
        assert_eq!(uninstall_command(&app, false).unwrap().args, "");
    }
}
