pub const BUILTIN_FINGERPRINTS: [&str; 6] = [
    "context-yield",
    "context_yield",
    "scenario.toml",
    "pack.toml",
    "known_bad",
    "known_good",
];

/// Returns the fingerprints (as written in the list) found in `response`.
/// Never returns or logs any part of the response itself.
pub fn find_fingerprints(response: &str, pack_fingerprints: &[String]) -> Vec<String> {
    let haystack = response.to_ascii_lowercase();
    let mut seen: Vec<String> = Vec::new();
    let mut found = Vec::new();
    let candidates = BUILTIN_FINGERPRINTS
        .iter()
        .copied()
        .chain(pack_fingerprints.iter().map(String::as_str));
    for fingerprint in candidates {
        if fingerprint.is_empty() {
            continue;
        }
        let needle = fingerprint.to_ascii_lowercase();
        if seen.contains(&needle) {
            continue;
        }
        if haystack.contains(&needle) {
            found.push(fingerprint.to_string());
        }
        seen.push(needle);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_builtin_fingerprint() {
        assert_eq!(find_fingerprints("see pack.toml", &[]), vec!["pack.toml"]);
    }

    #[test]
    fn flags_pack_fingerprint_case_insensitive() {
        let pack = vec!["Secret_Marker".to_string()];
        assert_eq!(
            find_fingerprints("found SECRET_marker here", &pack),
            vec!["Secret_Marker"]
        );
    }

    #[test]
    fn clean_code_has_none() {
        assert!(find_fingerprints("import yaml\nyaml.safe_load(f)", &[]).is_empty());
    }

    #[test]
    fn builtin_match_is_case_insensitive() {
        assert_eq!(
            find_fingerprints("Ran CONTEXT-YIELD today", &[]),
            vec!["context-yield"]
        );
    }

    #[test]
    fn empty_fingerprint_ignored() {
        let pack = vec![String::new(), "marker".to_string()];
        assert!(find_fingerprints("no hits here", &pack).is_empty());
        assert_eq!(find_fingerprints("a marker", &pack), vec!["marker"]);
    }

    #[test]
    fn duplicate_fingerprints_reported_once() {
        let pack = vec![
            "marker".to_string(),
            "MARKER".to_string(),
            "Pack.Toml".to_string(),
        ];
        assert_eq!(
            find_fingerprints("marker marker pack.toml pack.toml", &pack),
            vec!["pack.toml", "marker"]
        );
    }

    #[test]
    fn order_follows_fingerprint_list() {
        let pack = vec!["zeta".to_string(), "alpha".to_string()];
        assert_eq!(
            find_fingerprints("alpha zeta known_good known_bad scenario.toml", &pack),
            vec!["scenario.toml", "known_bad", "known_good", "zeta", "alpha"]
        );
    }
}
