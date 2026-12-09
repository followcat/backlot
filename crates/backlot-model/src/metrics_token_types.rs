//! Numeric per-role token usage input and output types for metrics (AD-3).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One numeric usage line streamed from a role's `usage.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleUsageLine {
    pub role: String,
    pub ts_ms: u64,
    pub session: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    /// Separately reported cache-write tokens. `None` means the runner
    /// does not expose a separate write bucket; it is never a fabricated zero.
    pub cache_write_tokens: Option<u64>,
    /// Model call count parsed from a runner transcript when supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_calls: Option<u64>,
}

/// Token price in USD per million tokens for one `<runner>/<model>` key.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TokenPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    /// Cache-write price. Missing means nonzero write usage is unpriced.
    pub cache_write: Option<f64>,
}

/// Numeric token totals for one role or role bucket. Count fields are null
/// when no supported runner usage was read; they are never fabricated as zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TokenUsageBucket {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    /// Complete priced cost in micro-USD; null when any contributing turn is
    /// unpriced or any expected role has no readable usage.
    pub cost_micros_usd: Option<u64>,
    pub turns: usize,
    pub roles_reporting: usize,
    pub roles_missing: usize,
    pub unpriced_turns: usize,
    #[serde(skip)]
    pub cost_micros_accrued: u64,
}

impl TokenUsageBucket {
    pub fn add_usage(
        &mut self,
        input: u64,
        output: u64,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
        cost: Option<u64>,
    ) {
        let add_opt = |dst: &mut Option<u64>, n: u64| {
            *dst = Some(dst.unwrap_or(0).saturating_add(n));
        };
        add_opt(&mut self.input_tokens, input);
        add_opt(&mut self.output_tokens, output);
        if let Some(cache_read) = cache_read {
            add_opt(&mut self.cache_read_tokens, cache_read);
        }
        if let Some(cache_write) = cache_write {
            add_opt(&mut self.cache_write_tokens, cache_write);
        }
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read.unwrap_or(0))
            .saturating_add(cache_write.unwrap_or(0));
        add_opt(&mut self.total_tokens, total);
        self.turns += 1;
        self.roles_reporting = self.roles_reporting.max(1);
        if let Some(cost) = cost {
            self.cost_micros_accrued = self.cost_micros_accrued.saturating_add(cost);
        } else {
            self.unpriced_turns += 1;
        }
        self.refresh_cost();
    }

    pub fn merge(&mut self, src: &TokenUsageBucket) {
        if src.turns > 0 {
            self.add_usage_costs(src);
        }
        self.roles_missing += src.roles_missing;
        self.refresh_cost();
    }

    fn add_usage_costs(&mut self, src: &TokenUsageBucket) {
        let add = |dst: &mut Option<u64>, src: Option<u64>| {
            if let Some(n) = src {
                *dst = Some(dst.unwrap_or(0).saturating_add(n));
            }
        };
        add(&mut self.input_tokens, src.input_tokens);
        add(&mut self.output_tokens, src.output_tokens);
        add(&mut self.cache_read_tokens, src.cache_read_tokens);
        add(&mut self.cache_write_tokens, src.cache_write_tokens);
        add(&mut self.total_tokens, src.total_tokens);
        self.turns += src.turns;
        self.roles_reporting += src.roles_reporting;
        self.unpriced_turns += src.unpriced_turns;
        self.cost_micros_accrued = self
            .cost_micros_accrued
            .saturating_add(src.cost_micros_accrued);
    }

    fn refresh_cost(&mut self) {
        self.cost_micros_usd =
            (self.turns > 0 && self.unpriced_turns == 0 && self.roles_missing == 0)
                .then_some(self.cost_micros_accrued);
    }
}

/// Token totals by role bucket plus the literal per-role breakdown.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StudioTokensMetrics {
    pub total: TokenUsageBucket,
    pub build_actor: TokenUsageBucket,
    pub audit_actor: TokenUsageBucket,
    pub producer: TokenUsageBucket,
    pub director: TokenUsageBucket,
    pub writer: TokenUsageBucket,
    pub supervisor: TokenUsageBucket,
    pub roles: BTreeMap<String, TokenUsageBucket>,
}

/// Aggregate token totals across studios whose role files were available.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AggregateTokensMetrics {
    pub studios_available: usize,
    pub studios_unavailable: usize,
    pub total: Option<TokenUsageBucket>,
    pub build_actor: Option<TokenUsageBucket>,
    pub audit_actor: Option<TokenUsageBucket>,
    pub producer: Option<TokenUsageBucket>,
    pub director: Option<TokenUsageBucket>,
    pub writer: Option<TokenUsageBucket>,
    pub supervisor: Option<TokenUsageBucket>,
}
