use std::collections::HashMap;
use std::sync::OnceLock;

static STRINGS: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();
static CURRENT_LANG: OnceLock<String> = OnceLock::new();

fn embedded() -> &'static HashMap<String, HashMap<String, String>> {
    STRINGS.get_or_init(|| {
        let mut map = HashMap::new();
        for (lang, json) in [
            ("en", include_str!("../i18n/en.json")),
            ("pt", include_str!("../i18n/pt.json")),
            ("es", include_str!("../i18n/es.json")),
        ] {
            if let Ok(v) = serde_json::from_str::<HashMap<String, String>>(json) {
                map.insert(lang.to_string(), v);
            }
        }
        map
    })
}

pub fn init() {
    CURRENT_LANG.get_or_init(detect_language);
}

/// Initialize with an explicit language ("en", "pt", "es") or "system"/empty for autodetect.
pub fn init_with(lang: Option<&str>) {
    let _ = CURRENT_LANG.get_or_init(|| {
        match lang {
            Some(l) if !l.is_empty() && l != "system" => normalize(l),
            _ => detect_language(),
        }
    });
}

fn detect_language() -> String {
    // Explicit config override: RAJA_LANG env var (REMO_LANG kept for compat)
    if let Ok(l) = std::env::var("RAJA_LANG").or_else(|_| std::env::var("REMO_LANG")) {
        if !l.is_empty() {
            return normalize(&l);
        }
    }
    // System locale
    for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() && v != "C" && v != "POSIX" {
                return normalize(&v);
            }
        }
    }
    "en".to_string()
}

fn normalize(tag: &str) -> String {
    let tag = tag
        .split(['.', '@', '_'])
        .next()
        .unwrap_or(tag)
        .to_lowercase();
    let tag = tag.as_str();
    match tag {
        "pt" | "pt_BR" | "pt_PT" => "pt".into(),
        "es" | "es_ES" | "es_MX" => "es".into(),
        "en" | "en_US" | "en_GB" => "en".into(),
        _ => {
            // try language subtag
            let sub = tag.split('-').next().unwrap_or(tag);
            match sub {
                "pt" => "pt".into(),
                "es" => "es".into(),
                "en" => "en".into(),
                _ => "en".into(),
            }
        }
    }
}

pub fn language() -> &'static str {
    CURRENT_LANG.get_or_init(detect_language)
}

/// Translate a key. Falls back to English, then to the key itself.
pub fn t(key: &str) -> String {
    let lang = language();
    let map = embedded();
    map.get(lang)
        .and_then(|m| m.get(key))
        .or_else(|| map.get("en").and_then(|m| m.get(key)))
        .cloned()
        .unwrap_or_else(|| key.to_string())
}

/// Translate with positional placeholders {0}, {1}, ...
pub fn tf(key: &str, args: &[&str]) -> String {
    let mut s = t(key);
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{}}}", i), a);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_maps_locales() {
        assert_eq!(normalize("pt"), "pt");
        assert_eq!(normalize("pt_BR"), "pt");
        assert_eq!(normalize("pt-PT"), "pt");
        assert_eq!(normalize("es"), "es");
        assert_eq!(normalize("es_MX"), "es");
        assert_eq!(normalize("es-ES"), "es");
        assert_eq!(normalize("en_US"), "en");
        assert_eq!(normalize("en-GB"), "en");
        assert_eq!(normalize("fr_FR"), "en");
        assert_eq!(normalize("de"), "en");
        assert_eq!(normalize("pt_BR.UTF-8"), "pt");
    }

    #[test]
    fn unknown_key_returns_key() {
        assert_eq!(t("definitely.not.a.real.key"), "definitely.not.a.real.key");
    }

    #[test]
    fn placeholders_are_substituted() {
        let s = tf("file.size.b", &["42"]);
        assert!(s.contains("42"));
        assert!(!s.contains("{0}"));
    }

    #[test]
    fn all_languages_embed_and_translate() {
        let map = embedded();
        assert!(map.contains_key("en"));
        assert!(map.contains_key("pt"));
        assert!(map.contains_key("es"));
        for lang in ["en", "pt", "es"] {
            let m = &map[lang];
            assert!(m.contains_key("action.open"), "missing action.open in {lang}");
            assert!(m.contains_key("app.tagline"), "missing app.tagline in {lang}");
        }
    }

    #[test]
    fn all_languages_have_same_keys() {
        // A missing translation silently falls back to English — this test
        // makes sure translators don't forget keys in pt/es.
        let map = embedded();
        let en_keys: std::collections::HashSet<_> = map["en"].keys().collect();
        for lang in ["pt", "es"] {
            let missing: Vec<_> = en_keys
                .iter()
                .filter(|k| !map[lang].contains_key(k.as_str()))
                .collect();
            assert!(missing.is_empty(), "{lang} missing keys: {missing:?}");
        }
    }

    #[test]
    fn tf_substitutes_multiple_placeholders() {
        let s = tf("msg.drop_confirm", &["3"]);
        assert!(s.contains('3'));
        assert!(!s.contains("{0}"));
        // Keys without placeholders pass through unchanged.
        assert_eq!(tf("app.name", &[]), t("app.name"));
    }

    #[test]
    fn normalize_edge_cases() {
        assert_eq!(normalize(""), "en");
        assert_eq!(normalize("PT_br"), "pt");
        assert_eq!(normalize("es-419"), "es");
        assert_eq!(normalize("en_US.UTF-8@euro"), "en");
        assert_eq!(normalize("zh_CN"), "en");
    }
}
