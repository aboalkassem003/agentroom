/// A random key for `op_key`, so a retried send never posts twice.
pub fn random_key() -> String {
    let part = || {
        format!(
            "{:x}",
            (js_sys::Math::random() * f64::from(u32::MAX)) as u32
        )
    };
    format!("web-{}{}{}", part(), part(), part())
}

/// `2026-12-26T19:53:00Z` → local `19:53`.
pub fn local_time(rfc3339: &str) -> String {
    let date = js_sys::Date::new(&wasm_bindgen_value(rfc3339));
    format!("{:02}:{:02}", date.get_hours(), date.get_minutes())
}

fn wasm_bindgen_value(s: &str) -> js_sys::JsString {
    js_sys::JsString::from(s)
}

/// Parses a snake_case enum value coming from a <select>.
pub fn parse_enum<T: serde::de::DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(value.to_string())).ok()
}

/// The snake_case text of an enum, as the API and the <select> use it.
pub fn enum_str<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}
