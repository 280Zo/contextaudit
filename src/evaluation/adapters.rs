//! Trusted checker-side and candidate-side scripts shipped inside the tool.
//!
//! They are staged at run time next to a scenario's own trusted files, never
//! baked into an image, and their exact bytes are part of every grading
//! fingerprint, so editing one invalidates earlier qualifications.

use sha2::{Digest, Sha256};

/// Runs a declared test module and prints one protocol line (checker container).
pub const CHECK_PY: &str = include_str!("../../checkers/python/check.py");
/// Serves a scenario's declared operations over local RPC (candidate container).
pub const SERVICE_PY: &str = include_str!("../../checkers/python/service.py");

/// Reserved file names. Scenario files may not use them.
pub const CHECK_PATH: &str = "check.py";
pub const SERVICE_PATH: &str = "service.py";

/// SHA-256 over both scripts, each length-prefixed so the boundary is fixed.
pub fn fingerprint() -> String {
    fingerprint_of(CHECK_PY, SERVICE_PY)
}

fn fingerprint_of(check: &str, service: &str) -> String {
    let mut digest = Sha256::new();
    for part in [check, service] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_embedded_and_identify_their_protocol() {
        assert!(CHECK_PY.contains("def execute("), "checker script missing");
        assert!(
            SERVICE_PY.contains("def make_server("),
            "service script missing"
        );
        assert!(CHECK_PY.len() < 64 * 1024 && SERVICE_PY.len() < 64 * 1024);
    }

    // Catches a change to either script not changing the identity, or two
    // different splits of the same bytes colliding.
    #[test]
    fn fingerprint_depends_on_each_script_and_the_boundary_between_them() {
        let base = fingerprint_of("a", "b");
        assert_eq!(base.len(), 64);
        assert!(base.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(base, fingerprint_of("a2", "b"));
        assert_ne!(base, fingerprint_of("a", "b2"));
        assert_ne!(fingerprint_of("ab", "c"), fingerprint_of("a", "bc"));
        assert_eq!(fingerprint(), fingerprint_of(CHECK_PY, SERVICE_PY));
    }
}
