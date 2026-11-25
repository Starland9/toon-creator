//! Structured text generation: `POST {base}/chat/completions` with a strict JSON schema
//! (contracts/provider-adapter.md section 3, research.md R2).
//!
//! The request forces the model to answer with JSON that matches the caller's schema
//! (`response_format.json_schema.strict`) and `provider.require_parameters` so that OpenRouter
//! only routes to providers that honour it. The call is paid and synchronous: a timeout after
//! the request left is `Ambiguous`, never retried blindly (constitution III).
//!
//! OpenRouter can report a failure inside an HTTP 200 answer (a top-level `error`,
//! `choices[0].error`, or `finish_reason: "error"`): [`interpret`] turns those into `Transient`
//! errors, an empty answer cut by the token limit into an `InvalidRequest` that says to raise
//! the budget, and content that is not JSON into an `InvalidRequest`.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tc_catalog::ModelSpec;
use tc_domain::UsdMicros;

use super::{OpenRouterAdapter, authorize, map_error};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, ensure_success_with, read_json, send_classified};
use crate::params::{GenericParams, build_body};
use crate::types::{GenOutput, Submission, TextRequest};

/// Longest provider message kept in an error, in characters.
const MAX_MESSAGE_CHARS: usize = 500;
/// Longest excerpt of an unparsable answer kept in an error, in characters.
const MAX_EXCERPT_CHARS: usize = 80;

/// `finish_reason` of a generation that hit the output token limit.
const FINISH_LENGTH: &str = "length";
/// `finish_reason` of a generation that failed midway.
const FINISH_ERROR: &str = "error";

/// A chat completion; every field is optional because errors also come as 200 answers.
#[derive(Debug, Deserialize)]
struct ChatCompletion {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    choices: Option<Vec<Choice>>,
    #[serde(default)]
    usage: Option<Value>,
    /// `{"code", "message", "metadata"}`.
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    message: Option<Message>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Message {
    /// A string (JSON text); `null` or absent when the model wrote nothing.
    #[serde(default)]
    content: Option<Value>,
}

/// Asks `model` to answer `req` with JSON matching `req.json_schema`.
pub(super) async fn submit(
    adapter: &OpenRouterAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &TextRequest,
) -> Result<Submission, ProviderError> {
    let body = request_body(model, req)?;
    let url = format!("{}/chat/completions", adapter.config().base_url);

    let request = authorize(
        ctx.http
            .post(&url, adapter.config().request_timeout)
            .json(&body),
        ctx.key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_error).await?;
    let completion: ChatCompletion = read_json(response, "OpenRouter", CallKind::Paid).await?;
    interpret(completion, req.max_output_tokens).map(Submission::Completed)
}

/// The body of the call: the catalog `defaults` (`reasoning`, `temperature`...) with the fields
/// below on top, which a default can never replace. A `provider` default (routing hints) is
/// kept and gets `require_parameters: true`.
fn request_body(model: &ModelSpec, req: &TextRequest) -> Result<Map<String, Value>, ProviderError> {
    if req.max_output_tokens == 0 {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            "max_output_tokens must be at least 1",
        ));
    }
    let mut body = build_body(model, &GenericParams::new())?;

    let mut routing = match body.remove("provider") {
        Some(Value::Object(hints)) => hints,
        _ => Map::new(),
    };
    routing.insert("require_parameters".to_owned(), Value::Bool(true));

    body.insert("model".to_owned(), Value::String(model.model_id.clone()));
    body.insert(
        "messages".to_owned(),
        json!([
            {"role": "system", "content": req.system},
            {"role": "user", "content": req.user},
        ]),
    );
    body.insert(
        "response_format".to_owned(),
        json!({
            "type": "json_schema",
            "json_schema": {
                "name": req.schema_name,
                "strict": true,
                "schema": req.json_schema,
            },
        }),
    );
    body.insert("provider".to_owned(), Value::Object(routing));
    body.insert("max_tokens".to_owned(), json!(req.max_output_tokens));
    Ok(body)
}

/// What a 200 answer says: the parsed JSON with the cost, or the error it hides.
fn interpret(completion: ChatCompletion, max_tokens: u32) -> Result<GenOutput, ProviderError> {
    if let Some(error) = &completion.error {
        return Err(embedded_error(error));
    }
    let Some(choice) = completion
        .choices
        .and_then(|choices| choices.into_iter().next())
    else {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from OpenRouter: the answer has no choice",
        ));
    };
    if let Some(error) = &choice.error {
        return Err(embedded_error(error));
    }
    let finish_reason = choice.finish_reason.as_deref();
    if finish_reason == Some(FINISH_ERROR) {
        return Err(ProviderError::new(
            ProviderErrorKind::Transient,
            "OpenRouter ended the generation with finish_reason \"error\" in an HTTP 200 answer",
        ));
    }
    let truncated = finish_reason == Some(FINISH_LENGTH);

    let content = match choice.message.and_then(|message| message.content) {
        Some(Value::String(text)) => text,
        None | Some(Value::Null) => String::new(),
        Some(_) => {
            return Err(ProviderError::new(
                ProviderErrorKind::InvalidRequest,
                "the model's answer has a content that is not text",
            ));
        }
    };
    if content.trim().is_empty() {
        let message = if truncated {
            format!(
                "the model returned an empty answer: it used its whole output budget \
                 (max_tokens = {max_tokens}) before writing anything; allow a larger \
                 max_tokens (max_output_tokens)"
            )
        } else {
            format!(
                "the model returned an empty answer (finish_reason: {})",
                finish_reason.unwrap_or("none")
            )
        };
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            message,
        ));
    }
    let json: Value = serde_json::from_str(&content).map_err(|err| {
        let message = if truncated {
            format!(
                "the model's answer was cut by the output limit (max_tokens = {max_tokens}) \
                 before the JSON was complete: {err}; allow a larger max_tokens \
                 (max_output_tokens)"
            )
        } else {
            let excerpt: String = content.trim().chars().take(MAX_EXCERPT_CHARS).collect();
            format!("the model's answer is not valid JSON: {err} (starts with {excerpt:?})")
        };
        ProviderError::new(ProviderErrorKind::InvalidRequest, message)
    })?;

    if let Some(id) = &completion.id {
        tracing::debug!(generation_id = %id, "OpenRouter generation completed");
    }
    let usage = completion.usage.filter(Value::is_object);
    let reported_cost = usage
        .as_ref()
        .and_then(|usage| usage.get("cost"))
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .map(UsdMicros::from_usd_f64);
    Ok(GenOutput {
        json: Some(json),
        reported_cost,
        raw_usage: usage,
        ..GenOutput::default()
    })
}

/// A `Transient` error for the `error` object found inside a 200 answer.
fn embedded_error(error: &Value) -> ProviderError {
    let message = error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .unwrap_or("no detail");
    let message: String = message.chars().take(MAX_MESSAGE_CHARS).collect();
    let mut failure = ProviderError::new(
        ProviderErrorKind::Transient,
        format!("OpenRouter reported an error inside an HTTP 200 answer: {message}"),
    );
    match error.get("code") {
        Some(Value::String(code)) => failure = failure.with_provider_code(code.clone()),
        Some(Value::Number(code)) => failure = failure.with_provider_code(code.to_string()),
        _ => {}
    }
    failure
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completion(value: Value) -> ChatCompletion {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_stopped_answer_is_parsed_with_its_cost_and_usage() {
        let output = interpret(
            completion(json!({
                "id": "gen-1",
                "choices": [{"finish_reason": "stop", "message": {"content": "{\"a\": [1, 2]}"}}],
                "usage": {"cost": 0.25, "total_tokens": 3}
            })),
            100,
        )
        .unwrap();
        assert_eq!(output.json, Some(json!({"a": [1, 2]})));
        assert_eq!(output.reported_cost, Some(UsdMicros::new(250_000)));
        assert_eq!(
            output.raw_usage,
            Some(json!({"cost": 0.25, "total_tokens": 3}))
        );
    }

    #[test]
    fn explicit_nulls_are_tolerated_where_the_api_may_send_them() {
        let err = interpret(
            completion(json!({"choices": null, "usage": null, "error": null, "id": null})),
            100,
        )
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown);

        let output = interpret(
            completion(
                json!({"choices": [{"finish_reason": null, "message": {"content": "[]"},
                "error": null}], "usage": null}),
            ),
            100,
        )
        .unwrap();
        assert_eq!(output.json, Some(json!([])));
        assert_eq!(output.raw_usage, None);
    }

    #[test]
    fn an_embedded_error_keeps_its_message_and_code() {
        for (error, message, code) in [
            (
                json!({"code": 502, "message": " upstream down "}),
                "upstream down",
                Some("502"),
            ),
            (
                json!({"code": "overloaded", "message": "busy"}),
                "busy",
                Some("overloaded"),
            ),
            (json!("plain text"), "plain text", None),
            (json!({}), "no detail", None),
        ] {
            let failure = embedded_error(&error);
            assert_eq!(failure.kind, ProviderErrorKind::Transient);
            assert!(failure.message.ends_with(message), "{}", failure.message);
            assert_eq!(failure.provider_code.as_deref(), code);
        }
        let long = embedded_error(&json!({"message": "x".repeat(5000)}));
        assert!(long.message.chars().count() < 700, "{}", long.message.len());
    }

    #[test]
    fn an_unparsable_answer_shows_only_a_short_excerpt() {
        let err = interpret(
            completion(json!({"choices": [{"finish_reason": "stop",
                "message": {"content": format!("not json {}", "y".repeat(1000))}}]})),
            100,
        )
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        assert!(err.message.len() < 400, "{}", err.message.len());
        assert!(err.message.contains("not json"), "{}", err.message);
    }
}
