//! `[prices]` user-config parsing for per-runner/model token costs.

use std::collections::BTreeMap;

fn price_number(table: &toml::Table, keys: &[&str]) -> Result<f64, String> {
    for key in keys {
        let Some(value) = table.get(*key) else {
            continue;
        };
        let n = value
            .as_float()
            .or_else(|| value.as_integer().map(|i| i as f64))
            .ok_or_else(|| format!("prices.{key} must be a number"))?;
        if !n.is_finite() || n < 0.0 {
            return Err(format!("prices.{key} must be a non-negative finite number"));
        }
        return Ok(n);
    }
    Ok(0.0)
}

fn opt_price_number(table: &toml::Table, keys: &[&str]) -> Result<Option<f64>, String> {
    keys.iter()
        .any(|k| table.contains_key(*k))
        .then(|| price_number(table, keys))
        .transpose()
}

/// Parse `[prices."<runner>/<model>"]` entries. Values are USD per million
/// tokens (`input`, `output`, `cache`; `cache_write` falls back to `cache`).
/// Parse errors carry TOML line/column only, never file contents.
pub fn prices_in(
    text: &str,
) -> Result<BTreeMap<String, backlot_model::metrics::TokenPrice>, String> {
    let v: toml::Value = toml::from_str(text).map_err(|e: toml::de::Error| {
        let mut out = String::from("invalid TOML");
        if let Some(span) = e.span() {
            out.push_str(&format!(
                " at {}",
                crate::config::line_col(text, span.start)
            ));
        }
        out
    })?;
    let mut out = BTreeMap::new();
    let Some(table) = v.get("prices").and_then(|p| p.as_table()) else {
        return Ok(out);
    };
    for (key, value) in table {
        let entry = value
            .as_table()
            .ok_or_else(|| "prices entries must be tables".to_string())?;
        let cache_read = opt_price_number(entry, &["cache_read", "cache_read_tokens", "cache"])?;
        let cache_write = opt_price_number(
            entry,
            &["cache_write", "cache_write_tokens", "cache_creation"],
        )?
        .or(cache_read);
        out.insert(
            key.clone(),
            backlot_model::metrics::TokenPrice {
                input: price_number(entry, &["input", "input_tokens"])?,
                output: price_number(entry, &["output", "output_tokens"])?,
                cache_read,
                cache_write,
            },
        );
    }
    Ok(out)
}

/// Parse per-model prices published in pi's `models.json` (`providers.<p>.models[].cost`).
/// Zeroed placeholder entries (`input == 0 && output == 0`) are skipped so
/// unpriced/free-tier catalog placeholders stay `None` rather than reporting `$0.00`.
pub(crate) fn pi_models_prices(
    bytes: &[u8],
) -> BTreeMap<String, backlot_model::metrics::TokenPrice> {
    let mut out = BTreeMap::new();
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return out;
    };
    let Some(providers) = root.get("providers").and_then(|v| v.as_object()) else {
        return out;
    };
    let num = |obj: &serde_json::Map<String, serde_json::Value>, key: &str| -> Option<f64> {
        let n = obj.get(key)?.as_f64()?;
        (n.is_finite() && n >= 0.0).then_some(n)
    };
    for (provider, pval) in providers {
        let Some(models) = pval.get("models").and_then(|v| v.as_array()) else {
            continue;
        };
        for m in models {
            let Some(id) = m
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(cost) = m.get("cost").and_then(|v| v.as_object()) else {
                continue;
            };
            let input = num(cost, "input").unwrap_or(0.0);
            let output = num(cost, "output").unwrap_or(0.0);
            if input == 0.0 && output == 0.0 {
                continue;
            }
            let cache_read = num(cost, "cacheRead");
            let cache_write = num(cost, "cacheWrite").or(cache_read);
            let price = backlot_model::metrics::TokenPrice {
                input,
                output,
                cache_read,
                cache_write,
            };
            // Register both `pi/<id>` (written by pi-sessions) and
            // `pi/<provider>/<id>` (fallback cast model spelling).
            out.entry(format!("pi/{id}")).or_insert(price);
            out.entry(format!("pi/{provider}/{id}")).or_insert(price);
        }
    }
    out
}

/// Load user-configured token prices, overlaid on any published `pi` catalog
/// prices from `<HOME>/.pi/agent/models.json` (explicit `[prices]` always wins).
pub fn prices(
    env: &crate::cli::Env,
) -> Result<BTreeMap<String, backlot_model::metrics::TokenPrice>, crate::cli::Fail> {
    let mut merged = env
        .get("HOME")
        .filter(|h| !h.is_empty())
        .and_then(|h| std::fs::read(std::path::Path::new(h).join(".pi/agent/models.json")).ok())
        .map(|bytes| pi_models_prices(&bytes))
        .unwrap_or_default();
    let path = crate::config::config_path(&env.vars);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(merged),
        Err(e) => {
            return Err(crate::cli::Fail::refused(format!(
                "read config failed: {e}"
            )));
        }
    };
    let explicit = prices_in(&text).map_err(crate::cli::Fail::refused)?;
    merged.extend(explicit);
    Ok(merged)
}
