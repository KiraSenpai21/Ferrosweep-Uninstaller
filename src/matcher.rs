//! Heuristics that decide whether a folder, file or registry key name
//! belongs to the app being removed.

use crate::model::InstalledApp;

/// Words too generic to identify an app on their own.
const STOPWORDS: &[&str] = &[
    "microsoft",
    "windows",
    "update",
    "updater",
    "updates",
    "common",
    "files",
    "program",
    "programs",
    "software",
    "system",
    "setup",
    "installer",
    "install",
    "uninstall",
    "uninstaller",
    "client",
    "service",
    "services",
    "tools",
    "tool",
    "runtime",
    "driver",
    "drivers",
    "apps",
    "application",
    "applications",
    "data",
    "user",
    "users",
    "edition",
    "version",
    "free",
    "plus",
    "home",
    "professional",
    "standard",
    "ultimate",
    "enterprise",
    "community",
    "launcher",
    "helper",
    "desktop",
    "cache",
    "temp",
    "local",
    "roaming",
    "packages",
    "package",
    "corporation",
    "company",
    "technologies",
    "technology",
    "games",
    "game",
    "studio",
    "suite",
    "manager",
    "viewer",
    "player",
    "browser",
    "reader",
    "editor",
    "x64",
    "x86",
    "amd64",
    "arm64",
    "bit",
    "64bit",
    "32bit",
    "the",
    "and",
    "for",
    "with",
    "inc",
    "llc",
    "ltd",
    "gmbh",
    "corp",
    "co",
];

/// Suffixes stripped from publisher names ("Foo Software Inc." -> "foo").
const PUBLISHER_SUFFIXES: &[&str] = &[
    "inc",
    "llc",
    "ltd",
    "limited",
    "gmbh",
    "corp",
    "corporation",
    "co",
    "company",
    "software",
    "technologies",
    "technology",
    "sa",
    "ag",
    "bv",
    "srl",
    "pty",
    "plc",
    "foundation",
    "project",
    "team",
    "development",
    "studios",
    "studio",
    "games",
    "group",
];

/// How a candidate name relates to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchStrength {
    /// Only one distinctive word of the app name matches.
    Token,
    /// The candidate is the publisher's folder/key (look inside it).
    Publisher,
    /// The candidate is a close variant of the app name.
    Strong,
    /// The candidate is the app name.
    Exact,
}

/// Lowercase and keep only letters and digits.
pub fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn is_version_word(w: &str) -> bool {
    let w = w.strip_prefix('v').unwrap_or(w);
    !w.is_empty() && w.chars().all(|c| c.is_ascii_digit())
}

/// The app name without parenthesised parts, versions and architecture
/// markers: "7-Zip 23.01 (x64)" -> "7zip".
pub fn core_name(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    // Split on whitespace only, so "7-Zip" stays a single word.
    let kept: Vec<String> = out
        .split_whitespace()
        .filter(|raw| {
            let n = normalize(raw);
            // Version-like words such as "23.01", "v2" or "2024".
            let versionish = raw.chars().any(|c| c.is_ascii_digit())
                && raw
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == 'v' || c == 'V' || c == '-');
            !n.is_empty()
                && !versionish
                && !is_version_word(&n)
                && !matches!(
                    n.as_str(),
                    "x64" | "x86" | "amd64" | "arm64" | "64bit" | "32bit"
                )
        })
        .map(normalize)
        .collect();
    let joined = kept.concat();
    if joined.is_empty() {
        normalize(name)
    } else {
        joined
    }
}

/// Publisher name without legal suffixes: "Mozilla Foundation" -> "mozilla".
pub fn core_publisher(publisher: &str) -> String {
    let mut ws: Vec<String> = words(publisher);
    while ws.len() > 1
        && ws
            .last()
            .is_some_and(|w| PUBLISHER_SUFFIXES.contains(&w.as_str()))
    {
        ws.pop();
    }
    ws.concat()
}

/// Matches candidate names against one app.
#[derive(Debug, Clone)]
pub struct AppMatcher {
    full: String,
    core: String,
    /// Core name with the publisher removed ("Mozilla Firefox" -> "firefox").
    core_no_publisher: Option<String>,
    /// First word of the name, if distinctive ("VLC media player" -> "vlc").
    first_word: Option<String>,
    tokens: Vec<String>,
    publishers: Vec<String>,
}

impl AppMatcher {
    pub fn new(app: &InstalledApp) -> Self {
        let full = normalize(&app.name);
        let core = core_name(&app.name);
        let mut publishers = Vec::new();
        if let Some(p) = app.publisher.as_deref() {
            for v in [normalize(p), core_publisher(p)] {
                if v.len() >= 2 && !publishers.contains(&v) {
                    publishers.push(v);
                }
            }
        }
        let core_no_publisher = publishers.iter().find_map(|p| {
            let rest = core.strip_prefix(p.as_str())?;
            (rest.len() >= 3).then(|| rest.to_string())
        });
        let first_word = words(&app.name).into_iter().next().filter(|w| {
            w.len() >= 3
                && !STOPWORDS.contains(&w.as_str())
                && !is_version_word(w)
                && !publishers.contains(w)
        });
        let tokens = words(&app.name)
            .into_iter()
            .filter(|w| {
                w.len() >= 4
                    && !STOPWORDS.contains(&w.as_str())
                    && !is_version_word(w)
                    && !publishers.contains(w)
                    && *w != core
            })
            .collect();
        Self {
            full,
            core,
            core_no_publisher,
            first_word,
            tokens,
            publishers,
        }
    }

    /// Classify a folder, file or key name. File extensions should be
    /// stripped by the caller.
    pub fn classify(&self, candidate: &str) -> Option<MatchStrength> {
        let c = normalize(candidate);
        if c.len() < 2 {
            return None;
        }
        let c_core = core_name(candidate);
        if c == self.full || c == self.core || c_core == self.core {
            return Some(MatchStrength::Exact);
        }
        if let Some(short) = &self.core_no_publisher {
            if c == *short || c_core == *short {
                return Some(MatchStrength::Strong);
            }
        }
        // Close variants: "notepadplusplus" vs "notepad", "vlcmediaplayer" vs "vlc".
        if self.core.len() >= 4 && c.starts_with(&self.core) {
            return Some(MatchStrength::Strong);
        }
        if c.len() >= 4 && self.core.starts_with(&c) && c.len() * 3 >= self.core.len() * 2 {
            return Some(MatchStrength::Strong);
        }
        if self.publishers.iter().any(|p| *p == c || *p == c_core) {
            return Some(MatchStrength::Publisher);
        }
        if self.first_word.as_deref() == Some(c.as_str()) {
            return Some(MatchStrength::Strong);
        }
        if self.tokens.contains(&c) {
            return Some(MatchStrength::Token);
        }
        None
    }

    /// True for app-name matches (not publisher folders or loose tokens).
    pub fn is_app_name(&self, candidate: &str) -> bool {
        matches!(
            self.classify(candidate),
            Some(MatchStrength::Exact | MatchStrength::Strong)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, publisher: Option<&str>) -> AppMatcher {
        AppMatcher::new(&InstalledApp::manual(name, publisher, None))
    }

    #[test]
    fn core_name_strips_versions_and_arch() {
        assert_eq!(core_name("7-Zip 23.01 (x64)"), "7zip");
        assert_eq!(core_name("Notepad++ (64-bit x64)"), "notepad");
        assert_eq!(core_name("VLC media player"), "vlcmediaplayer");
        assert_eq!(core_name("Python 3.12.1 (64-bit)"), "python");
        assert_eq!(core_name("Foo v2"), "foo");
    }

    #[test]
    fn publisher_suffixes() {
        assert_eq!(core_publisher("Mozilla Foundation"), "mozilla");
        assert_eq!(core_publisher("Igor Pavlov"), "igorpavlov");
        assert_eq!(core_publisher("Valve Corporation"), "valve");
        assert_eq!(core_publisher("Inc"), "inc");
    }

    #[test]
    fn exact_and_strong_matches() {
        let m = app("7-Zip 23.01 (x64)", Some("Igor Pavlov"));
        assert_eq!(m.classify("7-Zip"), Some(MatchStrength::Exact));
        assert_eq!(m.classify("7zip"), Some(MatchStrength::Exact));

        let m = app("Mozilla Firefox (x64 en-US)", Some("Mozilla"));
        assert_eq!(m.classify("Mozilla Firefox"), Some(MatchStrength::Exact));
        assert_eq!(m.classify("Firefox"), Some(MatchStrength::Strong));
        assert_eq!(m.classify("Mozilla"), Some(MatchStrength::Publisher));

        let m = app("VLC media player", Some("VideoLAN"));
        assert_eq!(m.classify("VLC"), Some(MatchStrength::Strong));
        assert_eq!(m.classify("Media"), Some(MatchStrength::Token));
        assert_eq!(m.classify("VideoLAN"), Some(MatchStrength::Publisher));
    }

    #[test]
    fn tokens_are_weak_matches() {
        let m = app("Audacity Sound Editor", Some("Audacity Team"));
        assert_eq!(m.classify("Sound"), Some(MatchStrength::Token));
        // Generic words never match.
        assert_eq!(m.classify("Editor"), None);
    }

    #[test]
    fn unrelated_names_do_not_match() {
        let m = app("Mozilla Firefox", Some("Mozilla"));
        assert_eq!(m.classify("Thunderbird"), None);
        assert_eq!(m.classify("Microsoft"), None);
        assert_eq!(m.classify("Fire"), None);
        assert_eq!(m.classify(""), None);
        let m = app("Go", None);
        assert_eq!(m.classify("Google"), None);
    }
}
