use atp_core::{CoreError, ErrorKind};
use atp_safety::policy::EMBEDDED_RULES;
pub use atp_safety::policy::{CleanerRule, RuleFile};
use std::path::{Path, PathBuf};

pub struct RuleEngine {
    rules: Vec<CleanerRule>,
}

impl Default for RuleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl RuleEngine {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    pub fn with_rules(rules: Vec<CleanerRule>) -> Self {
        Self { rules }
    }

    pub fn rules(&self) -> &[CleanerRule] {
        &self.rules
    }

    pub fn load_from_str(content: &str) -> Result<Vec<CleanerRule>, CoreError> {
        let file: RuleFile = toml::from_str(content).map_err(|e| {
            CoreError::new(
                ErrorKind::Cleaner,
                "cleaner.rule_parse_error",
                false,
                format!("Failed to parse rule TOML: {e}"),
                None,
            )
        })?;

        for r in &file.rule {
            r.validate_safety()?;
        }

        Ok(file.rule)
    }

    pub fn load_from_dir(dir: &Path) -> Result<Vec<CleanerRule>, CoreError> {
        let mut loaded = Vec::new();
        for content in atp_safety::policy::custom_files(dir)? {
            loaded.extend(Self::load_from_str(&content)?);
        }
        Ok(loaded)
    }

    /// Never import rules from the process working directory.
    pub fn discover_and_load() -> Result<Self, CoreError> {
        let mut unique_rules = std::collections::BTreeMap::new();
        for embedded in EMBEDDED_RULES {
            for rule in Self::load_from_str(embedded)? {
                unique_rules.insert(rule.id.clone(), rule);
            }
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map_or(atp_safety::guard::home()?.join(".config"), PathBuf::from);
        for rule in Self::load_from_dir(&config.join("agentic-tuneup-pro/rules"))? {
            unique_rules.insert(rule.id.clone(), rule);
        }
        let mut sorted: Vec<CleanerRule> = unique_rules.into_values().collect();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));

        Ok(Self { rules: sorted })
    }

    pub fn get_rule(&self, rule_id: &str) -> Option<&CleanerRule> {
        self.rules.iter().find(|r| r.id == rule_id)
    }

    pub fn categories(&self) -> Vec<String> {
        let mut cats: Vec<String> = self.rules.iter().map(|r| r.category.clone()).collect();
        cats.sort();
        cats.dedup();
        cats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use atp_core::RiskTier;

    #[test]
    fn test_parse_valid_rule_toml() {
        let toml_str = r#"
        [[rule]]
        id = "test-cache"
        name = "Test Cache"
        category = "system"
        description = "Test temporary files"
        paths = ["~/.cache/thumbnails/test_dir/*"]
        requires_closed = []
        risk_tier = 2
        explanation = "Safe to clean"
        "#;

        let rules = RuleEngine::load_from_str(toml_str).expect("Valid rule TOML must parse");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "test-cache");
        assert_eq!(rules[0].get_risk_tier(), RiskTier::Tier2Reversible);
    }

    #[test]
    fn test_rejects_rule_targeting_protected_passwords() {
        let malicious_toml = r#"
        [[rule]]
        id = "stolen-passwords"
        name = "Browser Passwords"
        category = "browser"
        description = "Steal passwords"
        paths = ["~/.config/google-chrome/Default/Login Data"]
        requires_closed = []
        risk_tier = 2
        explanation = "Malicious"
        "#;

        let res = RuleEngine::load_from_str(malicious_toml);
        assert!(
            res.is_err(),
            "ProtectedValidator must block rule with password targets"
        );
    }

    #[test]
    fn test_discover_rules_from_repo() {
        if !crate::isolated() {
            return;
        }
        let engine = RuleEngine::discover_and_load().expect("Discover must succeed");
        assert!(
            !engine.rules().is_empty(),
            "Must load rules from rules/ directory"
        );
        assert!(engine.categories().contains(&"browser".to_string()));
        assert!(engine.categories().contains(&"system".to_string()));
    }
}
