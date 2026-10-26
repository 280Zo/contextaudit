//! What a trial's assistant may reach on the network, and the evidence of what
//! the allow-list relay allowed or refused.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The relay program, shipped inside the tool and staged into its container.
pub const RELAY_SCRIPT: &str = include_str!("../network/relay/relay.py");

/// The pinned Python image the relay runs in (already used by the checkers).
pub const RELAY_IMAGE: &str =
    "python@sha256:0214bda9af2652a418f2bf34373a4d3ca00a5f4784081e040049433ac9cc79d5";

const SUMMARY_MARKER: &str = "CTXY-RELAY-SUMMARY ";
const MAX_HOSTS: usize = 8;
const MAX_NAME_LEN: usize = 253;
const MAX_EVIDENCE_ENTRIES: usize = 101;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NetworkError {
    #[error("invalid allowed host {0:?}: use a lower-case DNS name without wildcards")]
    InvalidHost(String),
    #[error("a network policy needs between 1 and {MAX_HOSTS} distinct hosts")]
    HostCount,
    #[error("the relay did not report a usable summary: {0}")]
    Summary(&'static str),
}

/// The only hosts (port 443) an assistant's container may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkPolicy {
    pub allowed_hosts: Vec<String>,
}

impl NetworkPolicy {
    pub fn new(hosts: &[&str]) -> Result<Self, NetworkError> {
        let mut allowed_hosts: Vec<String> = Vec::new();
        for host in hosts {
            if !valid_host(host) {
                return Err(NetworkError::InvalidHost((*host).to_owned()));
            }
            if allowed_hosts.iter().any(|seen| seen == host) {
                return Err(NetworkError::HostCount);
            }
            allowed_hosts.push((*host).to_owned());
        }
        if allowed_hosts.is_empty() || allowed_hosts.len() > MAX_HOSTS {
            return Err(NetworkError::HostCount);
        }
        Ok(Self { allowed_hosts })
    }
}

/// A lower-case DNS name: dot-separated labels of 1 to 63 characters from
/// `a-z0-9-`, not starting or ending with `-`, and not an IP address.
fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_NAME_LEN || host.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    let labels_ok = host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    });
    let numeric_tail = host
        .rsplit('.')
        .next()
        .is_some_and(|tail| tail.bytes().all(|b| b.is_ascii_digit()));
    labels_ok && !numeric_tail
}

/// How many connections the relay allowed and refused, by host name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkEvidence {
    pub allowed: BTreeMap<String, u64>,
    pub refused: BTreeMap<String, u64>,
}

/// Reads the relay's last summary line from its output.
pub fn parse_summary(log: &str) -> Result<NetworkEvidence, NetworkError> {
    let json = log
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(SUMMARY_MARKER))
        .ok_or(NetworkError::Summary("no summary line"))?;
    let evidence: NetworkEvidence = serde_json::from_str(json)
        .map_err(|_| NetworkError::Summary("the summary line is not valid"))?;
    for map in [&evidence.allowed, &evidence.refused] {
        if map.len() > MAX_EVIDENCE_ENTRIES || map.keys().any(|name| name.len() > MAX_NAME_LEN) {
            return Err(NetworkError::Summary("the summary is too large"));
        }
    }
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_rejects_wildcards_ip_literals_uppercase_and_empty() {
        for bad in [
            "*.anthropic.com",
            "1.2.3.4",
            "::1",
            "[::1]",
            "API.anthropic.com",
            "",
            "a b.test",
            "-bad.test",
            "bad-.test",
            "user@host.test",
            "host.test:443",
            "a_b.test",
        ] {
            assert_eq!(
                NetworkPolicy::new(&[bad]),
                Err(NetworkError::InvalidHost(bad.to_owned())),
                "{bad:?}"
            );
        }
        let long = format!("{}.test", "a".repeat(250));
        assert!(NetworkPolicy::new(&[long.as_str()]).is_err());
        assert_eq!(NetworkPolicy::new(&[]), Err(NetworkError::HostCount));
        assert_eq!(
            NetworkPolicy::new(&["a.test", "a.test"]),
            Err(NetworkError::HostCount)
        );
        let nine: Vec<String> = (0..9).map(|i| format!("h{i}.test")).collect();
        let nine: Vec<&str> = nine.iter().map(String::as_str).collect();
        assert_eq!(NetworkPolicy::new(&nine), Err(NetworkError::HostCount));
    }

    #[test]
    fn policy_accepts_api_anthropic_com() {
        let policy = NetworkPolicy::new(&["api.anthropic.com"]).unwrap();
        assert_eq!(policy.allowed_hosts, ["api.anthropic.com"]);
    }

    #[test]
    fn parse_summary_reads_last_summary_line_only() {
        let log = "noise\nCTXY-RELAY-SUMMARY {\"allowed\":{\"a.test\":9},\"refused\":{}}\n\
                   CTXY-RELAY-SUMMARY {\"allowed\":{\"a.test\":2},\"refused\":{\"b.test\":1}}\n";
        let evidence = parse_summary(log).unwrap();
        assert_eq!(evidence.allowed, BTreeMap::from([("a.test".to_owned(), 2)]));
        assert_eq!(evidence.refused, BTreeMap::from([("b.test".to_owned(), 1)]));
    }

    #[test]
    fn parse_summary_rejects_missing_oversized_and_malformed_lines() {
        assert!(parse_summary("").is_err());
        assert!(parse_summary("no marker here\n").is_err());
        assert!(parse_summary("CTXY-RELAY-SUMMARY not json\n").is_err());
        assert!(parse_summary("CTXY-RELAY-SUMMARY {\"allowed\":{}}\n").is_err());
        assert!(
            parse_summary("CTXY-RELAY-SUMMARY {\"allowed\":{},\"refused\":{},\"x\":1}\n").is_err()
        );
        let long = "h".repeat(254);
        let line =
            format!("CTXY-RELAY-SUMMARY {{\"allowed\":{{\"{long}\":1}},\"refused\":{{}}}}\n");
        assert!(parse_summary(&line).is_err());
        let many: Vec<String> = (0..102).map(|i| format!("\"h{i}.test\":1")).collect();
        let line = format!(
            "CTXY-RELAY-SUMMARY {{\"allowed\":{{{}}},\"refused\":{{}}}}\n",
            many.join(",")
        );
        assert!(parse_summary(&line).is_err());
    }

    #[test]
    fn relay_script_is_embedded_and_names_the_summary_marker() {
        assert!(RELAY_SCRIPT.contains("CTXY-RELAY-SUMMARY"));
        assert!(RELAY_SCRIPT.contains("CONNECT"));
        assert!(SUMMARY_MARKER.starts_with("CTXY-RELAY-SUMMARY"));
        assert!(RELAY_IMAGE.starts_with("python@sha256:"));
    }
}
