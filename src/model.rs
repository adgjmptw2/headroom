use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Claude,
    Codex,
    Agy,
    /// OpenCode Go (its official usage endpoint).
    OpenCode,
}

impl Vendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Vendor::Claude => "claude",
            Vendor::Codex => "codex",
            Vendor::Agy => "agy",
            Vendor::OpenCode => "opencode",
        }
    }
}

pub const FIVE_HOUR: &str = "five_hour";
pub const WEEKLY: &str = "weekly";
/// OpenCode Go's third limit (resets with the paid period).
pub const MONTHLY: &str = "monthly";

/// Window name from its length: `five_hour`, `weekly`, or `<minutes>m` for anything else.
pub fn window_key(minutes: Option<u64>) -> String {
    match minutes {
        Some(300) => FIVE_HOUR.to_owned(),
        Some(10_080) => WEEKLY.to_owned(),
        Some(m) => format!("{m}m"),
        None => "unknown".to_owned(),
    }
}

/// Sort rank so the short window comes first.
pub fn window_rank(window: &str) -> u64 {
    match window {
        FIVE_HOUR => 300,
        WEEKLY => 10_080,
        MONTHLY => 43_200,
        w => w.strip_suffix('m').and_then(|n| n.parse().ok()).unwrap_or(u64::MAX),
    }
}

/// One reading of one limit window of one account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// When the vendor reported the value (epoch ms).
    pub t: i64,
    pub vendor: Vendor,
    /// Stable account id: the config folder id (see `paths::folder_id`) or `agy`.
    pub account: String,
    pub window: String,
    /// Model group for vendors that report several (agy: "Gemini Models").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub used_percent: f64,
    /// When the window resets (epoch seconds), if the vendor said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    /// `statusline`, `rollout` or `agy-usage`.
    pub source: String,
}

/// Latest reset time accepted (year 3000); anything beyond is a broken reading and is dropped.
const MAX_RESET_S: i64 = 32_503_680_000;

impl Sample {
    /// Times in a range the rest of the code can multiply and compare safely.
    pub fn sane(&self) -> bool {
        (0..=MAX_RESET_S * 1000).contains(&self.t)
            && self.resets_at.is_none_or(|r| (0..=MAX_RESET_S).contains(&r))
            && self.used_percent.is_finite()
    }

    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.vendor.as_str(),
            self.account,
            self.group.as_deref().unwrap_or(""),
            self.window
        )
    }
}

/// Clamp to 0–100 and keep two decimals so repeated readings compare equal.
pub fn percent(v: f64) -> f64 {
    (v.clamp(0.0, 100.0) * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_names() {
        assert_eq!(window_key(Some(300)), "five_hour");
        assert_eq!(window_key(Some(10_080)), "weekly");
        assert_eq!(window_key(Some(1440)), "1440m");
        assert!(window_rank("five_hour") < window_rank("1440m"));
        assert!(window_rank("1440m") < window_rank("weekly"));
        assert_eq!(percent(25.593_376), 25.59);
        assert_eq!(percent(-3.0), 0.0);
    }
}
