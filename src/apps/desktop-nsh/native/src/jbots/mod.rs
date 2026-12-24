//! Build-time JBots shell policy, independent of backend readiness.
pub(super) fn product_links() -> String {
    if option_env!("JBOTS_SERVICES") != Some("1") {
        return String::new();
    }
    let configured = |value: Option<&str>| !value.unwrap_or_default().trim().is_empty();
    serde_json::json!({
        "account": configured(option_env!("JBOTS_ACCOUNT_URL")),
        "remote": configured(option_env!("JBOTS_ACCOUNT_URL"))
            && configured(option_env!("JBOTS_DIRECTORY_URL"))
            && configured(option_env!("JBOTS_RELAY_URL")),
        "market": configured(option_env!("JBOTS_MARKET_URL")),
        "skills": configured(option_env!("JBOTS_SKILLS_URL")),
        "home": option_env!("JBOTS_HOME_URL"),
        "help": option_env!("JBOTS_HELP_URL"),
        "feedback": option_env!("JBOTS_FEEDBACK_URL"),
        "repo": option_env!("JBOTS_REPO_URL"),
        "releases": option_env!("JBOTS_RELEASES_URL"),
        "license": option_env!("JBOTS_LICENSE_URL"),
        "phone": option_env!("JBOTS_PHONE_URL"),
        "atlas": option_env!("JBOTS_ATLAS_URL"),
        "updates": configured(option_env!("JBOTS_UPDATE_URL"))
            && configured(option_env!("JBOTS_UPDATE_PUBKEY")),
    })
    .to_string()
}
