use chrono::{DateTime, Local};
use serde_json::{json, Value};

pub(crate) fn format_local_time(utc_rfc3339: &str) -> String {
    DateTime::parse_from_rfc3339(utc_rfc3339)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|_| utc_rfc3339.to_string())
}

pub(crate) const MAX_RESPONSE_BYTES: usize = 800_000;

/// Ceiling for the compact text answers: about 10k tokens, well under what a client shows.
pub(crate) const MAX_TEXT_BYTES: usize = 40_000;
/// Ceiling for `gm_context`, which is read at every session start.
pub(crate) const CONTEXT_MAX_BYTES: usize = 8_000;

/// Defaults of the `limit` argument, shared by the handlers and the tool schemas.
pub(crate) const LIMIT_EDGES: usize = 15;
pub(crate) const LIMIT_MATCHES: usize = 5;
pub(crate) const LIMIT_FN_IMPACT: usize = 50;
pub(crate) const LIMIT_IMPACT: usize = 100;
pub(crate) const LIMIT_CROSS: usize = 5;
pub(crate) const LIMIT_CYCLES: usize = 20;

/// A positive integer argument; `0` counts as `1` so that no list comes back empty on purpose.
pub(crate) fn usize_arg(args: &Value, key: &str, default: usize) -> usize {
    args.get(key).and_then(Value::as_u64).map_or(default, |n| (n as usize).max(1))
}

/// `text` cut to at most `max` bytes, on a char boundary.
pub(crate) fn cut_at_char_boundary(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// `text` cut at the last whole line within `max` bytes, with a note saying so.
pub(crate) fn cap_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let head = cut_at_char_boundary(text, max);
    let head = head.rfind('\n').map_or(head, |i| &head[..i]);
    format!("{head}\n\n… output cut at {max} bytes ({} total).", text.len())
}

/// Source lines kept in full; longer symbols show their first and last lines.
const SOURCE_FULL_LINES: usize = 100;
const SOURCE_HEAD_LINES: usize = 60;
const SOURCE_TAIL_LINES: usize = 20;

/// Pushes `content` as a fenced block, shortened to its head and tail past 100 lines. The one
/// way any tool shows source.
pub(crate) fn push_source(lines: &mut Vec<String>, content: Option<&str>) {
    let Some(content) = content.filter(|c| !c.is_empty()) else { return };
    let all: Vec<&str> = content.lines().collect();
    if all.len() <= SOURCE_FULL_LINES {
        lines.push(format!("\n```\n{content}\n```"));
        return;
    }
    let head = all[..SOURCE_HEAD_LINES].join("\n");
    let tail = all[all.len() - SOURCE_TAIL_LINES..].join("\n");
    lines.push(format!("\n```\n{head}\n// ... ({} lines total)\n{tail}\n```", all.len()));
}

pub(crate) fn text_content(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

pub(crate) fn json_text(v: &Value) -> Value {
    let pretty = serde_json::to_string_pretty(v).unwrap_or_default();
    if pretty.len() <= MAX_RESPONSE_BYTES {
        return text_content(&pretty);
    }
    truncate_response(v)
}

pub(crate) fn truncate_response(v: &Value) -> Value {
    let obj = match v.as_object() {
        Some(o) => o,
        None => {
            let s = serde_json::to_string_pretty(v).unwrap_or_default();
            let truncated = cut_at_char_boundary(&s, MAX_RESPONSE_BYTES);
            return text_content(&format!("{truncated}\n\n⚠ Response truncated. Use limit/offset parameters to paginate."));
        }
    };

    let mut shrunk = serde_json::Map::new();
    for (key, val) in obj {
        if let Some(arr) = val.as_array() {
            if serde_json::to_string(val).unwrap_or_default().len() > MAX_RESPONSE_BYTES / 2 {
                let take = (arr.len() / 4).max(10).min(arr.len());
                let truncated: Vec<Value> = arr.iter().take(take).cloned().collect();
                shrunk.insert(key.clone(), json!(truncated));
                shrunk.insert(
                    format!("{key}_pagination"),
                    json!({
                        "shown": take,
                        "total": arr.len(),
                        "next_offset": take,
                        "hint": format!("Use offset={} and limit={} to fetch the next page", take, take)
                    }),
                );
                continue;
            }
        }
        shrunk.insert(key.clone(), val.clone());
    }

    let result = Value::Object(shrunk);
    let pretty = serde_json::to_string_pretty(&result).unwrap_or_default();
    if pretty.len() > MAX_RESPONSE_BYTES {
        let truncated = cut_at_char_boundary(&pretty, MAX_RESPONSE_BYTES);
        text_content(&format!("{truncated}\n\n⚠ Response truncated. Use limit/offset parameters to paginate."))
    } else {
        text_content(&pretty)
    }
}

pub(crate) fn err_text(msg: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg }],
        "isError": true
    })
}

/// A signature on one line, cut to `max` characters: multi-line signatures (object parameters,
/// long generics) made one search hit take ten lines.
pub(crate) fn one_line(sig: &str, max: usize) -> String {
    let flat = sig.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Signature length shown on one line.
pub(crate) const SIGNATURE_CHARS: usize = 120;

/// `  name [kind] file:line`, then the signature on its own line when there is one.
pub(crate) fn symbol_line(name: &str, kind: &str, file: &str, line: i64, signature: Option<&str>) -> String {
    let sig = one_line(signature.unwrap_or(""), SIGNATURE_CHARS);
    if sig.is_empty() {
        format!("  {name} [{kind}] {file}:{line}")
    } else {
        format!("  {name} [{kind}] {file}:{line}\n    ({sig})")
    }
}

/// [`symbol_line`] of a symbol or edge as JSON.
pub(crate) fn compact_symbol_line(s: &Value) -> String {
    let str_of = |k: &str| s.get(k).and_then(|v| v.as_str());
    symbol_line(
        str_of("name").unwrap_or("?"),
        str_of("kind").unwrap_or("?"),
        str_of("file").unwrap_or("?"),
        s.get("line_start").and_then(|v| v.as_i64()).unwrap_or(0),
        str_of("signature"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: &Value) -> &str {
        v["content"][0]["text"].as_str().unwrap()
    }

    #[test]
    fn cap_text_cuts_on_a_line_and_a_char_boundary() {
        assert_eq!(cap_text("short", 100), "short");
        let out = cap_text("aaaa\nbbbb\ncccc", 12);
        assert!(out.starts_with("aaaa\nbbbb\n\n"), "{out}");
        assert!(!out.contains("cccc") && out.contains("output cut at 12 bytes"), "{out}");
        // No newline to cut at, and the limit falls inside a 2-byte char.
        let out = cap_text(&"é".repeat(20), 5);
        assert!(out.starts_with("éé\n\n"), "{out}");
    }

    #[test]
    fn truncate_response_cuts_on_a_char_boundary() {
        // Pretty JSON of a string starts with `"`, so every 2-byte `é` starts on an odd byte and
        // MAX_RESPONSE_BYTES (even) falls inside one.
        let long = "é".repeat(MAX_RESPONSE_BYTES);
        let out = truncate_response(&json!(long));
        assert!(text(&out).starts_with('"'));
        assert!(text(&out).contains("Response truncated"));

        // An object whose only field is a huge string isn't shrunk, so it's hard-cut too. Its
        // pretty form has a 10-byte prefix before the string, so the extra `x` makes the `é`s
        // start on odd bytes again.
        let out = truncate_response(&json!({ "a": format!("x{long}") }));
        assert!(text(&out).contains("Response truncated"));
        assert!(text(&out).len() < MAX_RESPONSE_BYTES + 100);
    }
}

#[cfg(test)]
mod one_line_tests {
    use super::one_line;

    #[test]
    fn signatures_take_one_line() {
        assert_eq!(one_line("(\n  amount: number,\n  currency: string\n): string", 120), "( amount: number, currency: string ): string");
        let long = "x".repeat(200);
        let cut = one_line(&long, 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
        assert_eq!(one_line("", 120), "");
    }
}
