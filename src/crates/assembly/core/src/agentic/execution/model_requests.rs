//! Model I/O for a single execution attempt. Round recovery and cancellation
//! stay with the caller, including after the response stream has opened.

use std::sync::Arc;

use crate::infrastructure::ai::{AIClient, AIClientFactory, StreamResponse};
use crate::util::errors::OpenBitFunResult;
use crate::util::types::{Message, ToolDefinition};
use openbitfun_ai_adapters::tool_call_accumulator::ToolCallCompletion;
use openbitfun_ai_adapters::ModelExchangeTraceConfig;
use openbitfun_core_types::ModelRequestContext;

/// A refusal can arrive on an otherwise successful stream after text or tool deltas.
pub(super) fn is_refusal(reason: Option<&str>, completion: Option<ToolCallCompletion>) -> bool {
    completion.is_some_and(ToolCallCompletion::is_rejected)
        || reason.is_some_and(|reason| {
            matches!(
                reason.trim().to_ascii_lowercase().as_str(),
                "refusal"
                    | "content_filter"
                    | "incomplete:content_filter"
                    | "safety"
                    | "recitation"
                    | "blocklist"
                    | "prohibited_content"
                    | "spii"
            )
        })
}

pub(super) fn is_context_limit(reason: Option<&str>) -> bool {
    reason.is_some_and(|r| {
        r.trim()
            .eq_ignore_ascii_case("model_context_window_exceeded")
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextResponseIssue {
    Refusal,
    OutputLimit,
    ContextLimit,
    ToolCalls,
    Incomplete,
}

impl TextResponseIssue {
    pub(super) fn diagnostic(self) -> &'static str {
        match self {
            Self::Refusal => "refusal",
            Self::OutputLimit => "output_limit",
            Self::ContextLimit => "context_limit",
            Self::ToolCalls => "tool_calls",
            Self::Incomplete => "incomplete_response",
        }
    }
}

/// Only complete, plain-text replies can replace context or become input suggestions.
/// Legacy compatible endpoints may omit the finish reason. Anthropic Messages
/// reports end_turn or a custom stop_sequence for a completed answer.
pub(super) fn text_response_issue(
    format: &str,
    response: &openbitfun_ai_adapters::GeminiResponse,
) -> Option<TextResponseIssue> {
    let reason = response.finish_reason.as_deref().map(str::trim);
    let completion = response.tool_call_completion;
    if is_refusal(reason, completion) {
        return Some(TextResponseIssue::Refusal);
    }
    if is_context_limit(reason) {
        return Some(TextResponseIssue::ContextLimit);
    }
    if reason.is_some_and(super::is_token_limit_finish_reason)
        || completion == Some(ToolCallCompletion::OutputLimit)
    {
        return Some(TextResponseIssue::OutputLimit);
    }
    if response.tool_calls.is_some() {
        return Some(TextResponseIssue::ToolCalls);
    }
    let complete = if format.trim().eq_ignore_ascii_case("anthropic") {
        reason.is_some_and(|r| {
            r.eq_ignore_ascii_case("end_turn") || r.eq_ignore_ascii_case("stop_sequence")
        })
    } else {
        reason.is_none_or(|r| {
            r.is_empty()
                || r.eq_ignore_ascii_case("stop")
                || r.eq_ignore_ascii_case("end_turn")
                || r.eq_ignore_ascii_case("completed")
        })
    };
    (!complete).then_some(TextResponseIssue::Incomplete)
}

#[async_trait::async_trait]
pub trait ModelRequests: Send + Sync {
    async fn client_factory(&self) -> OpenBitFunResult<Arc<AIClientFactory>>;

    async fn send_once(
        &self,
        client: &AIClient,
        messages: Vec<Message>,
        tools: Option<Vec<ToolDefinition>>,
        context: ModelRequestContext,
        trace: Option<ModelExchangeTraceConfig>,
    ) -> anyhow::Result<StreamResponse>;
}

/// Product configuration can replace its factory between turns.
pub struct ProductModelRequests;

#[async_trait::async_trait]
impl ModelRequests for ProductModelRequests {
    async fn client_factory(&self) -> OpenBitFunResult<Arc<AIClientFactory>> {
        AIClientFactory::get_global().await
    }

    async fn send_once(
        &self,
        client: &AIClient,
        messages: Vec<Message>,
        tools: Option<Vec<ToolDefinition>>,
        context: ModelRequestContext,
        trace: Option<ModelExchangeTraceConfig>,
    ) -> anyhow::Result<StreamResponse> {
        client
            .send_message_stream_once_with_request_context(messages, tools, Some(context), trace)
            .await
    }
}
