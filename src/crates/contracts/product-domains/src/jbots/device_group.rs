pub(super) const DEVICE_GROUP_ACCOUNT_PREFIX: &str = "jbots-";

/// Whether an account id is in the canonical JBots device group namespace.
pub fn is_device_group_account_id(account_id: &str) -> bool {
    account_id
        .strip_prefix(DEVICE_GROUP_ACCOUNT_PREFIX)
        .is_some_and(|suffix| {
            suffix.len() == 32
                && suffix
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}
