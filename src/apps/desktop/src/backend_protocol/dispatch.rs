//! Helpers used by the generated command dispatcher.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::host::unsupported_in_native_host;

/// Reads one command argument the way Tauri does: by its (camelCase) key
/// from the argument object. A missing key deserializes from `null`, so
/// `Option` parameters are optional and required ones report the key.
pub(super) fn arg<T: DeserializeOwned>(
    args: &Value,
    key: &str,
    command: &str,
) -> Result<T, String> {
    const ACCESS_KEY_ARGS_ERROR: &str =
        "invalid args for command `account_github_start`: expected { request: { accessKey, deviceName } } or {}";
    let access_key_command = command == "account_github_start";
    // Reject a flat credential payload rather than treating it as a legacy
    // no-argument GitHub start. Never echo a malformed credential payload.
    if access_key_command && !args.is_null() {
        let valid = args.as_object().is_some_and(|args| {
            args.iter()
                .all(|(name, value)| name == key && (value.is_object() || value.is_null()))
        });
        if !valid {
            return Err(ACCESS_KEY_ARGS_ERROR.to_string());
        }
    }
    let value = args.get(key).cloned().unwrap_or(Value::Null);
    let missing = value.is_null() && args.get(key).is_none();
    serde_json::from_value(value).map_err(|error| {
        if access_key_command {
            ACCESS_KEY_ARGS_ERROR.to_string()
        } else if missing {
            format!("invalid args `{key}` for command `{command}`: command {command} missing required key {key}")
        } else {
            format!("invalid args `{key}` for command `{command}`: {error}")
        }
    })
}

/// The answer for a command this backend does not register.
pub(super) fn unsupported(command: &str) -> Result<Value, String> {
    Err(unsupported_in_native_host(command))
}

fn error_text<E: Serialize>(error: E) -> String {
    match serde_json::to_value(&error) {
        Ok(Value::String(text)) => text,
        Ok(value) => value.to_string(),
        Err(serialize_error) => format!("failed to serialize command error: {serialize_error}"),
    }
}

fn ok_value<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value)
        .map_err(|error| format!("failed to serialize command response: {error}"))
}

/// At each generated call site the concrete return type selects how to finish:
/// the inherent method unwraps a Result, and the trait handles plain values.
pub(super) struct CommandResponse<T>(pub(super) T);

impl<T: Serialize, E: Serialize> CommandResponse<Result<T, E>> {
    pub(super) fn finish(self) -> Result<Value, String> {
        match self.0 {
            Ok(value) => ok_value(value),
            Err(error) => Err(error_text(error)),
        }
    }
}

pub(super) trait SerializeResponse {
    fn finish(self) -> Result<Value, String>;
}

impl<T: Serialize> SerializeResponse for CommandResponse<T> {
    fn finish(self) -> Result<Value, String> {
        ok_value(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishes_results_values_and_structured_errors() {
        let ok: Result<u32, String> = Ok(3);
        assert_eq!(CommandResponse(ok).finish(), Ok(Value::from(3)));
        let err: Result<u32, String> = Err("boom".into());
        assert_eq!(CommandResponse(err).finish(), Err("boom".to_string()));
        let structured: Result<(), serde_json::Value> = Err(serde_json::json!({"code": "x"}));
        assert_eq!(
            CommandResponse(structured).finish(),
            Err("{\"code\":\"x\"}".to_string())
        );
        let plain = true;
        assert_eq!(CommandResponse(plain).finish(), Ok(Value::Bool(true)));
        let unit = ();
        assert_eq!(CommandResponse(unit).finish(), Ok(Value::Null));
    }

    #[test]
    fn account_github_start_reads_wrapped_keys_and_keeps_legacy_empty_args() {
        use openbitfun_services_integrations::account_identity::AccessKeySignInRequest;
        use serde_json::json;

        let parse = |args: &Value| {
            arg::<Option<AccessKeySignInRequest>>(args, "request", "account_github_start")
        };
        assert!(matches!(parse(&json!({})), Ok(None)));
        assert!(matches!(
            parse(&json!({"request": {"accessKey": "test-key", "deviceName": "desk"}})),
            Ok(Some(_))
        ));

        for malformed in [
            json!({"accessKey": "test-key", "deviceName": "desk"}),
            json!({"request": "test-key"}),
            json!({"request": ["test-key", "desk"]}),
            json!({"request": {"accessKey": "test-key"}}),
        ] {
            assert!(matches!(parse(&malformed), Err(error) if !error.contains("test-key")));
        }
    }

    #[test]
    fn reads_optional_and_required_arguments() {
        let args = serde_json::json!({"request": {"a": 1}});
        let missing: Option<u32> = arg(&args, "other", "cmd").unwrap();
        assert_eq!(missing, None);
        let error = arg::<u32>(&args, "other", "cmd").unwrap_err();
        assert!(error.contains("missing required key other"), "{error}");
    }
}
