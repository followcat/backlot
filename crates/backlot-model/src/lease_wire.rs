//! Wire payload for the core `backlot-lease` document published by `backlot server run`.

use serde::{Deserialize, Serialize};

/// Core document name under which `backlot server run` publishes its liveness lease.
pub const LEASE_DOC_NAME: &str = "backlot-lease";

/// Schema version understood by this build of `backlot` and `hc-tui`.
pub const LEASE_SCHEMA: u32 = 1;

/// Default lease TTL advertised while a server daemon is live (ms).
pub const LEASE_DEFAULT_TTL_MS: u64 = 20_000;

/// Maximum lease TTL accepted by watchers (`ttl_ms == 0` means stopped; `> max` fails closed).
pub const LEASE_MAX_TTL_MS: u64 = 60_000;

/// Allowed clock skew into the future for `renewed_ms` before failing closed (ms).
pub const LEASE_FUTURE_SKEW_MS: u64 = 5_000;

/// Liveness lease published to `hc` core doc `backlot-lease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerLeaseDoc {
    /// Schema version (`LEASE_SCHEMA`).
    pub v: u32,
    /// `HC_SESSION` name this server belongs to.
    pub session: String,
    /// Daemon process ID on the server host.
    pub pid: u32,
    /// Wall-clock renewal timestamp (Unix epoch ms).
    pub renewed_ms: u64,
    /// Validity window in ms (`0` = cleanly stopped).
    pub ttl_ms: u64,
}

impl ServerLeaseDoc {
    /// Whether this lease is structurally valid and live at `now_ms` (Unix epoch ms).
    pub fn is_live_at(&self, now_ms: u64) -> bool {
        self.v == LEASE_SCHEMA
            && !self.session.trim().is_empty()
            && self.ttl_ms > 0
            && self.ttl_ms <= LEASE_MAX_TTL_MS
            && self.renewed_ms <= now_ms.saturating_add(LEASE_FUTURE_SKEW_MS)
            && now_ms <= self.expires_at_ms()
    }

    /// Wall-clock expiration timestamp (Unix epoch ms).
    pub fn expires_at_ms(&self) -> u64 {
        self.renewed_ms.saturating_add(self.ttl_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ServerLeaseDoc {
        ServerLeaseDoc {
            v: LEASE_SCHEMA,
            session: "studio-a".to_owned(),
            pid: 4242,
            renewed_ms: 100_000,
            ttl_ms: LEASE_DEFAULT_TTL_MS,
        }
    }

    #[test]
    fn round_trip_json_and_liveness_boundaries() {
        let lease = sample();
        let json = serde_json::to_string(&lease).expect("serialize");
        let back: ServerLeaseDoc = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, lease);
        assert!(back.is_live_at(100_000));
        assert!(back.is_live_at(120_000));
        assert!(!back.is_live_at(120_001));
    }

    #[test]
    fn rejects_invalid_schema_empty_session_zero_or_excess_ttl_and_future_skew() {
        let mut lease = sample();
        lease.v = 2;
        assert!(!lease.is_live_at(100_000));

        let mut lease = sample();
        lease.session = "   ".to_owned();
        assert!(!lease.is_live_at(100_000));

        let mut lease = sample();
        lease.ttl_ms = 0;
        assert!(!lease.is_live_at(100_000));

        let mut lease = sample();
        lease.ttl_ms = LEASE_MAX_TTL_MS;
        assert!(lease.is_live_at(100_000));
        lease.ttl_ms = LEASE_MAX_TTL_MS + 1;
        assert!(!lease.is_live_at(100_000));

        let mut lease = sample();
        lease.renewed_ms = 100_000 + LEASE_FUTURE_SKEW_MS;
        assert!(lease.is_live_at(100_000));
        lease.renewed_ms += 1;
        assert!(!lease.is_live_at(100_000));
    }
}
