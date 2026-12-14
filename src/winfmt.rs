//! Reading and writing Windows data formats: scheduled-task XML, firewall
//! rule strings, `.reg` files and the Startup "approved" flags. Pure
//! functions, so they can be tested on any system.

/// Decode a text file that may be UTF-16 (as task files are) or UTF-8.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8]| {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    // UTF-16 without a byte order mark: every other byte of ASCII text is 0.
    if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 {
        return utf16(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Text inside the first `<tag>…</tag>` of `xml`.
fn element<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(&xml[start..end])
}

/// What Ferrosweep needs to know about a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskInfo {
    /// Programs the task runs, each with its arguments.
    pub actions: Vec<(String, String)>,
    pub enabled: bool,
    /// Runs when a user logs on or when Windows starts.
    pub at_startup: bool,
}

/// Read a task definition (the XML Windows stores under `System32\Tasks`).
pub fn parse_task_xml(xml: &str) -> TaskInfo {
    let mut actions = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Exec>") {
        let after = &rest[start + "<Exec>".len()..];
        let end = after.find("</Exec>").unwrap_or(after.len());
        let block = &after[..end];
        if let Some(cmd) = element(block, "Command") {
            let args = element(block, "Arguments")
                .map(xml_unescape)
                .unwrap_or_default();
            actions.push((xml_unescape(cmd.trim()), args.trim().to_string()));
        }
        rest = &after[end..];
    }
    // <Enabled> also appears inside triggers; the task's own switch is in <Settings>.
    let enabled = element(xml, "Settings")
        .and_then(|s| element(s, "Enabled"))
        .is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"));
    let at_startup = ["<LogonTrigger", "<BootTrigger"]
        .iter()
        .any(|t| xml.contains(t));
    TaskInfo {
        actions,
        enabled,
        at_startup,
    }
}

/// A Windows Firewall rule, from its registry string
/// (`v2.30|Action=Allow|Dir=In|App=C:\…\x.exe|Name=…|`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirewallRule {
    pub name: String,
    pub app: Option<String>,
    pub service: Option<String>,
}

pub fn parse_firewall_rule(data: &str) -> FirewallRule {
    let mut rule = FirewallRule::default();
    for field in data.split('|') {
        let Some((k, v)) = field.split_once('=') else {
            continue;
        };
        match k {
            "Name" => rule.name = v.to_string(),
            "App" => rule.app = Some(v.to_string()),
            "Svc" => rule.service = Some(v.to_string()),
            _ => {}
        }
    }
    rule
}

/// A `.reg` file that restores exactly one registry value, so restoring it
/// leaves the key's other values alone. `key` is the full key name
/// (`HKEY_CURRENT_USER\…`), `kind` the value's registry type and `data` its
/// raw bytes. Returned as text; `reg.exe import` expects it as UTF-16.
pub fn reg_value_file(key: &str, value: &str, kind: u32, data: &[u8]) -> String {
    let name = if value.is_empty() {
        "@".to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    };
    // hex(<type>): works for every value type, so nothing is lost.
    let mut line = format!("{name}=hex({kind:x}):");
    let bytes: Vec<String> = data.iter().map(|b| format!("{b:02x}")).collect();
    for (i, chunk) in bytes.chunks(25).enumerate() {
        if i > 0 {
            line.push_str(",\\\r\n  ");
        }
        line.push_str(&chunk.join(","));
    }
    format!("Windows Registry Editor Version 5.00\r\n\r\n[{key}]\r\n{line}\r\n\r\n")
}

/// UTF-16 LE with a byte order mark, as `reg.exe import` reads it.
pub fn utf16_file(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// Split an icon location (`"C:\\…\\app.exe",-101` or `C:\\…\\app.ico`) into
/// the file and the icon's index (negative numbers are resource ids).
/// Environment variables in the path are expanded.
pub fn parse_icon_spec(spec: &str) -> Option<(String, i32)> {
    let spec = spec.trim().trim_start_matches('@');
    let (path, index) = match spec.rsplit_once(',') {
        Some((p, i)) if i.trim().parse::<i32>().is_ok() => {
            (p, i.trim().parse::<i32>().unwrap_or(0))
        }
        _ => (spec, 0),
    };
    let path = crate::cmdline::expand_env(path.trim().trim_matches('"').trim());
    (!path.is_empty()).then_some((path, index))
}

/// Windows Installer keys programs by a "packed" form of their product
/// code: `{12345678-9ABC-DEF0-1234-56789ABCDEF0}` becomes
/// `87654321CBA90FED21436587A9CBED0F` (the first three parts reversed, the
/// last two byte by byte).
pub fn msi_packed_guid(guid: &str) -> Option<String> {
    let g = guid.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<&str> = g.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    if parts.len() != 5
        || parts
            .iter()
            .zip(lens)
            .any(|(p, l)| p.len() != l || !p.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return None;
    }
    let mut out = String::with_capacity(32);
    for p in &parts[..3] {
        out.extend(p.chars().rev());
    }
    for p in &parts[3..] {
        let b = p.as_bytes();
        for pair in b.chunks(2) {
            out.push(pair[1] as char);
            out.push(pair[0] as char);
        }
    }
    Some(out.to_ascii_uppercase())
}

/// Windows' Startup "approved" flag (the switch in Task Manager's Startup
/// tab): the first byte is even when the entry is on, odd when it is off.
pub fn approved_is_enabled(data: &[u8]) -> bool {
    data.first().is_none_or(|b| b & 1 == 0)
}

/// The flag value for turning an entry on or off. `filetime` is the time
/// it was turned off (Windows shows it), in 100 ns units since 1601.
pub fn approved_value(enabled: bool, filetime: u64) -> Vec<u8> {
    let mut v = vec![if enabled { 0x02 } else { 0x03 }, 0, 0, 0];
    v.extend(if enabled { 0u64 } else { filetime }.to_le_bytes());
    v
}

/// Now as a Windows FILETIME.
pub fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (unix.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(unix.subsec_nanos() / 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK: &str = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled></LogonTrigger>
  </Triggers>
  <Settings>
    <Enabled>false</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"C:\Program Files\Widgetron\updater.exe"</Command>
      <Arguments>--check &amp; --quiet</Arguments>
    </Exec>
    <Exec><Command>C:\Tools\other.exe</Command></Exec>
  </Actions>
</Task>"#;

    #[test]
    fn reads_task_definitions() {
        let t = parse_task_xml(TASK);
        assert_eq!(
            t.actions,
            vec![
                (
                    r#""C:\Program Files\Widgetron\updater.exe""#.to_string(),
                    "--check & --quiet".to_string()
                ),
                (r"C:\Tools\other.exe".to_string(), String::new()),
            ]
        );
        assert!(!t.enabled, "the Settings switch wins over the trigger's");
        assert!(t.at_startup);
        let plain =
            parse_task_xml("<Task><Actions><Exec><Command>a.exe</Command></Exec></Actions></Task>");
        assert!(plain.enabled && !plain.at_startup);
    }

    #[test]
    fn decodes_utf16_and_utf8() {
        let mut bom = vec![0xFF, 0xFE];
        bom.extend("<Task/>".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(decode_text(&bom), "<Task/>");
        let no_bom: Vec<u8> = "<Task/>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_text(&no_bom), "<Task/>");
        assert_eq!(decode_text(b"\xEF\xBB\xBF<Task/>"), "<Task/>");
        assert_eq!(decode_text(b"<Task/>"), "<Task/>");
    }

    #[test]
    fn reads_firewall_rules() {
        let r = parse_firewall_rule(
            r"v2.30|Action=Allow|Active=TRUE|Dir=In|Protocol=6|App=C:\Program Files\Widgetron\w.exe|Name=Widgetron|",
        );
        assert_eq!(r.name, "Widgetron");
        assert_eq!(r.app.as_deref(), Some(r"C:\Program Files\Widgetron\w.exe"));
        assert_eq!(
            parse_firewall_rule("v2.30|Svc=Dnscache|Name=@x.dll,-1|")
                .service
                .as_deref(),
            Some("Dnscache")
        );
    }

    #[test]
    fn writes_single_value_reg_files() {
        let f = reg_value_file(
            r"HKEY_CURRENT_USER\Software\A",
            r#"Tr"ay\x"#,
            1,
            &[0x41, 0, 0, 0],
        );
        assert!(f.starts_with(
            "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\A]\r\n"
        ));
        assert!(f.contains(r#""Tr\"ay\\x"=hex(1):41,00,00,00"#), "{f}");
        let default = reg_value_file("HKEY_CURRENT_USER\\X", "", 4, &[1, 0, 0, 0]);
        assert!(default.contains("@=hex(4):01,00,00,00"));
        // Long values wrap like regedit's output.
        let long = reg_value_file("HKEY_CURRENT_USER\\X", "v", 3, &[0xAB; 60]);
        assert_eq!(long.matches(",\\\r\n  ").count(), 2);
        assert_eq!(utf16_file("A")[..4], [0xFF, 0xFE, 0x41, 0x00]);
    }

    #[test]
    fn icon_specs() {
        assert_eq!(
            parse_icon_spec(r#""C:\Program Files\W\w.exe",0"#),
            Some((r"C:\Program Files\W\w.exe".into(), 0))
        );
        assert_eq!(
            parse_icon_spec(r"C:\W\w.dll,-101"),
            Some((r"C:\W\w.dll".into(), -101))
        );
        assert_eq!(
            parse_icon_spec(r"C:\W\app.ico"),
            Some((r"C:\W\app.ico".into(), 0))
        );
        assert_eq!(
            parse_icon_spec(r"C:\Odd,Name\app.exe"),
            Some((r"C:\Odd,Name\app.exe".into(), 0))
        );
        assert_eq!(parse_icon_spec("  "), None);
    }

    #[test]
    fn packs_msi_product_codes() {
        // Each of the first three parts reversed; the last two byte by byte.
        assert_eq!(
            msi_packed_guid("{12345678-9ABC-DEF0-1234-56789ABCDEF0}").as_deref(),
            Some("87654321CBA90FED21436587A9CBED0F")
        );
        assert_eq!(
            msi_packed_guid("{12345678-9abc-def0-1234-56789abcdef0}").as_deref(),
            Some("87654321CBA90FED21436587A9CBED0F")
        );
        assert_eq!(msi_packed_guid("not-a-guid"), None);
        assert_eq!(
            msi_packed_guid("{1234567-9ABC-DEF0-1234-56789ABCDEF0}"),
            None
        );
    }

    #[test]
    fn startup_approved_flags() {
        assert!(approved_is_enabled(&[0x02, 0, 0, 0]));
        assert!(approved_is_enabled(&[0x06]));
        assert!(!approved_is_enabled(&[0x03, 0, 0, 0]));
        assert!(!approved_is_enabled(&[0x07]));
        assert!(approved_is_enabled(&[]));
        let off = approved_value(false, 0x0102_0304_0506_0708);
        assert_eq!(off.len(), 12);
        assert!(!approved_is_enabled(&off));
        assert_eq!(
            approved_value(true, 99),
            vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert!(filetime_now() > 133_000_000_000_000_000);
    }
}
