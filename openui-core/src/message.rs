//! Host-owned OpenUI message sections (prompt specification §7).
//! Only the decoded content goes to StreamingParser. Context is never source.
use crate::Value;
use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
};
use serde_json::Value as Json;

pub const CONTENT_BYTES: usize = crate::diagnostic::MAX_SOURCE_BYTES;
pub const CONTEXT_BYTES: usize = 16 * 1024;
pub const MESSAGE_BYTES: usize = CONTENT_BYTES + CONTEXT_BYTES + 1024;
const DEPTH: usize = 16;
const MARKER: &str = "]]>openui:";
const CONTENT: &str = "]]>openui:content";
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Debug)]
pub struct Message {
    pub source: String,
    pub context: Json,
    pub complete: bool,
}

fn to_json(v: &Value, depth: usize, left: &mut usize) -> Result<Json> {
    if depth > DEPTH {
        return Err("form state too deep");
    }
    *left = left.checked_sub(1).ok_or("form state too large")?;
    Ok(match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Num(n) => Json::Number(serde_json::Number::from_f64(*n).ok_or("nonfinite state")?),
        Value::Str(s) => {
            *left = left.checked_sub(s.len()).ok_or("form state too large")?;
            Json::String(s.clone())
        }
        Value::Array(items) => Json::Array(
            items
                .iter()
                .map(|v| to_json(v, depth + 1, left))
                .collect::<Result<_>>()?,
        ),
        Value::Object(items) => {
            let mut out = serde_json::Map::new();
            for (key, v) in items {
                *left = left.checked_sub(key.len()).ok_or("form state too large")?;
                out.insert(key.clone(), to_json(v, depth + 1, left)?);
            }
            Json::Object(out)
        }
    })
}

fn from_json(v: &Json, depth: usize) -> Result<Value> {
    if depth > DEPTH {
        return Err("form state too deep");
    }
    Ok(match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Num(n.as_f64().ok_or("invalid number")?),
        Json::String(s) => Value::Str(s.clone()),
        Json::Array(a) => Value::Array(
            a.iter()
                .map(|v| from_json(v, depth + 1))
                .collect::<Result<_>>()?,
        ),
        Json::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| Ok((k.clone(), from_json(v, depth + 1)?)))
                .collect::<Result<_>>()?,
        ),
    })
}

fn kind(line: &str) -> Option<&str> {
    let k = line.strip_prefix(MARKER)?.split('?').next()?;
    (!k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase())).then_some(k)
}

// Regeneration can append a fresh content marker directly to a cut-off line.
fn restart(line: &str) -> Option<usize> {
    line.rmatch_indices(CONTENT).find_map(|(i, _)| {
        let rest = &line[i + CONTENT.len()..];
        (rest.is_empty() || rest.starts_with('?')).then_some(i)
    })
}

// Keep serde_json's recursive descent well below its host-side limit.
// Two outer objects hold the context and formState. Quoted braces are data.
fn check_depth(json: &str) -> Result<()> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for b in json.bytes() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'{' | b'[' if !quoted => {
                depth += 1;
                if depth > DEPTH + 2 {
                    return Err("message context too deep");
                }
            }
            b'}' | b']' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

impl Message {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > MESSAGE_BYTES {
            return Err("message too large");
        }
        let mut source = String::new();
        let mut context = String::new();
        let mut section = "content";
        let mut complete = false;
        for line in raw.split_inclusive('\n') {
            let text = line.strip_suffix('\n').unwrap_or(line);
            let text = text.strip_suffix('\r').unwrap_or(text);
            if restart(text).is_some() {
                source.clear();
                context.clear();
                complete = false;
                section = "content";
                continue;
            }
            let body = match section {
                "content" => Some(&mut source),
                "context" => Some(&mut context),
                _ => None,
            };
            if let Some(k) = kind(text) {
                if let Some(body) = body {
                    if body.ends_with('\n') {
                        body.pop();
                        if body.ends_with('\r') {
                            body.pop();
                        }
                    }
                }
                if k == "end" {
                    complete = true;
                } else {
                    section = k;
                    if k == "context" {
                        context.clear();
                    }
                }
            } else if let Some(body) = body {
                body.push_str(line);
            }
        }
        if source.len() > CONTENT_BYTES || context.len() > CONTEXT_BYTES {
            return Err("message section too large");
        }
        let context = if context.is_empty() {
            Json::Null
        } else {
            check_depth(&context)?;
            serde_json::from_str(&context).map_err(|_| "invalid message context")?
        };
        Ok(Self {
            source,
            context,
            complete,
        })
    }

    pub fn vars(&self) -> Result<BTreeMap<String, Value>> {
        let form = self.context.get("formState").unwrap_or(&self.context);
        let mut vars = BTreeMap::new();
        if let Some(fields) = form.as_object() {
            for (key, v) in fields {
                if !key.starts_with('$') && self.context.get("formState").is_none() {
                    continue;
                }
                let key = key.strip_prefix('$').unwrap_or(key);
                if key.is_empty() || key.starts_with("__openui_") {
                    continue;
                }
                vars.insert(key.to_string(), from_json(v, 0)?);
            }
        }
        Ok(vars)
    }

    pub fn store(source: &str, vars: &BTreeMap<String, Value>) -> Result<String> {
        if source.len() > CONTENT_BYTES {
            return Err("program too large");
        }
        if source
            .lines()
            .any(|line| kind(line).is_some() || restart(line).is_some())
        {
            return Err("marker in program");
        }
        let mut out = format!("{CONTENT}\n{source}\n");
        if !vars.is_empty() {
            let mut left = CONTEXT_BYTES;
            let mut fields = serde_json::Map::new();
            for (key, v) in vars {
                left = left.checked_sub(key.len()).ok_or("form state too large")?;
                fields.insert(format!("${key}"), to_json(v, 0, &mut left)?);
            }
            // A literal inline content marker in a JSON string must not
            // restart the host message. JSON decodes the escape losslessly.
            let json =
                format!("{{\"formState\":{}}}", Json::Object(fields)).replace('>', "\\u003e");
            if json.len() > CONTEXT_BYTES {
                return Err("form state too large");
            }
            out.push_str("]]>openui:context\n");
            out.push_str(&json);
            out.push('\n');
        }
        out.push_str("]]>openui:end\n");
        Ok(out)
    }
}
