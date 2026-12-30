//! The account IM view available to the agent, independent of the device it inspects.
use openbitfun_product_domains::fleet::{
    FleetBotsResponse, FleetDeviceState, NotificationReadiness,
};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AccountImState {
    Ready,
    Incomplete,
    NoBoundIm,
    WeixinUnavailable,
    Unavailable,
}

/// Account projection shared by Remote Connect inspection and NotifyUser.
/// Only expose device labels and channel state. Fleet rows also carry chat IDs,
/// session IDs, pairing codes and provider diagnostics that must stay private.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountImStatus<'a> {
    pub(super) status: AccountImState,
    preferred_channel: Option<&'a str>,
    bound_channels: Vec<Value>,
}

impl<'a> AccountImStatus<'a> {
    pub(super) fn from_fleet(bots: Option<&'a FleetBotsResponse>, now_ms: i64) -> Self {
        let mut bound_channels = Vec::new();
        let mut weixin_unavailable = false;
        let preferred_channel = bots
            .and_then(|bots| bots.notification_target(now_ms))
            .map(|ch| ch.bot_type.as_str());
        if let Some(bots) = bots {
            for ch in bots.channels.iter().filter(|ch| ch.paired) {
                let readiness = ch.notification_readiness(now_ms);
                weixin_unavailable |= matches!(
                    readiness,
                    NotificationReadiness::WeixinUnavailable
                        | NotificationReadiness::WeixinWindowExpired
                );
                let device_name = ch.owner_device_name.as_deref().filter(|name| {
                    !name.trim().is_empty() && Some(*name) != ch.owner_device_id.as_deref()
                });
                bound_channels.push(json!({
                    "method": ch.bot_type,
                    "deviceName": device_name,
                    "ownerOnline": ch.owner_online,
                    "state": ch.state,
                    "notification": readiness,
                }));
            }
        }
        let status = if preferred_channel.is_some() {
            AccountImState::Ready
        } else if bound_channels.is_empty()
            && bots.is_none_or(|view| {
                !view.legacy_unreported_devices.is_empty()
                    || view.host_candidates.iter().any(|device| {
                        matches!(
                            device.state,
                            FleetDeviceState::Stale
                                | FleetDeviceState::Unreachable
                                | FleetDeviceState::NotIndexed
                        )
                    })
            })
        {
            AccountImState::Incomplete
        } else if bound_channels.is_empty() {
            AccountImState::NoBoundIm
        } else if weixin_unavailable {
            AccountImState::WeixinUnavailable
        } else {
            AccountImState::Unavailable
        };
        Self {
            status,
            preferred_channel,
            bound_channels,
        }
    }
}
