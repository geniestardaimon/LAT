//! Per-response validation for scenario steps (`"expect"` in the scenario file).
//!
//! Validation runs only when a step declares expectations, so the default hot
//! path keeps streaming bodies without buffering them.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

/// How much of a response body is kept for validation.
pub use crate::limits::CHECK_BODY_LIMIT;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// Accepted status codes; empty means any.
    #[serde(default)]
    pub status: Vec<u16>,
    /// The body must contain this literal text.
    #[serde(default)]
    pub contains: Option<String>,
    /// The body must match this regular expression.
    #[serde(default)]
    pub regex: Option<String>,
    /// JSON pointer-ish path -> expected value, e.g. {"$.ok": "true"}.
    #[serde(default)]
    pub json: BTreeMap<String, String>,
}

impl Expect {
    pub fn is_empty(&self) -> bool {
        self.status.is_empty()
            && self.contains.is_none()
            && self.regex.is_none()
            && self.json.is_empty()
    }

    /// Compile the regular expression once so the hot path does not pay for it.
    pub fn compile(&self) -> Result<Compiler> {
        let regex = match &self.regex {
            Some(pattern) => Some(
                regex::Regex::new(pattern)
                    .with_context(|| format!("invalid expect regex {pattern:?}"))?,
            ),
            None => None,
        };
        Ok(Compiler {
            status: self.status.clone(),
            contains: self.contains.clone(),
            regex,
            json: self.json.clone(),
        })
    }
}

/// A compiled expectation, cheap to evaluate per response.
#[derive(Debug, Clone)]
pub struct Compiler {
    status: Vec<u16>,
    contains: Option<String>,
    regex: Option<regex::Regex>,
    json: BTreeMap<String, String>,
}

impl Compiler {
    /// True when evaluating this expectation needs the response body.
    pub fn needs_body(&self) -> bool {
        self.contains.is_some() || self.regex.is_some() || !self.json.is_empty()
    }

    pub fn check(&self, status: u16, body: &[u8]) -> Result<()> {
        if !self.status.is_empty() && !self.status.contains(&status) {
            bail!("status {status} not in {:?}", self.status);
        }
        if self.contains.is_none() && self.regex.is_none() && self.json.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(body);
        if let Some(needle) = &self.contains {
            if !text.contains(needle.as_str()) {
                bail!("body does not contain {needle:?}");
            }
        }
        if let Some(regex) = &self.regex {
            if !regex.is_match(&text) {
                bail!("body does not match {:?}", regex.as_str());
            }
        }
        if !self.json.is_empty() {
            let value: serde_json::Value =
                serde_json::from_str(&text).context("response body is not JSON")?;
            for (path, expected) in &self.json {
                let found = lookup(&value, path)
                    .with_context(|| format!("JSON path {path} is missing from the response"))?;
                let rendered = match found {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if rendered != *expected {
                    bail!("JSON path {path} does not match the expected value");
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn lookup<'a>(
    value: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let trimmed = path.strip_prefix("$.").or_else(|| path.strip_prefix('$'));
    let rest = trimmed.unwrap_or(path).trim_start_matches('.');
    if rest.is_empty() {
        return Some(value);
    }
    rest.split('.').try_fold(value, |current, key| {
        if let Ok(index) = key.parse::<usize>() {
            return current.get(index);
        }
        current.get(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compiled(expect: Expect) -> Compiler {
        expect.compile().unwrap()
    }

    #[test]
    fn accepts_a_matching_response() {
        let expect = Expect {
            status: vec![200],
            contains: Some("pong".to_owned()),
            regex: Some(r"pong$".to_owned()),
            json: BTreeMap::new(),
        };
        assert!(compiled(expect).check(200, b"ping pong").is_ok());
        let expect = Expect {
            status: vec![200],
            contains: None,
            regex: None,
            json: BTreeMap::from([("$.ok".to_owned(), "true".to_owned())]),
        };
        assert!(compiled(expect).check(200, br#"{"ok": true}"#).is_ok());
    }

    #[test]
    fn rejects_mismatches() {
        let expect = Expect {
            status: vec![200],
            contains: None,
            regex: None,
            json: BTreeMap::new(),
        };
        let compiler = compiled(expect);
        assert!(compiler.check(500, b"").is_err());

        let expect = Expect {
            status: Vec::new(),
            contains: Some("pong".to_owned()),
            regex: None,
            json: BTreeMap::new(),
        };
        assert!(compiled(expect).check(200, b"ping").is_err());

        let expect = Expect {
            status: Vec::new(),
            contains: None,
            regex: Some(r"^\d+$".to_owned()),
            json: BTreeMap::new(),
        };
        assert!(compiled(expect).check(200, b"abc").is_err());

        let expect = Expect {
            status: Vec::new(),
            contains: None,
            regex: None,
            json: BTreeMap::from([("$.ok".to_owned(), "true".to_owned())]),
        };
        assert!(compiled(expect).check(200, b"not json").is_err());
    }

    #[test]
    fn navigates_nested_json_paths() {
        let value: serde_json::Value =
            serde_json::from_str(r#"{"a":{"list":[{"id":7}]},"ok":true}"#).unwrap();
        assert_eq!(lookup(&value, "$.a.list.0.id").unwrap().as_u64(), Some(7));
        assert_eq!(lookup(&value, "$.ok").unwrap().as_bool(), Some(true));
        assert!(lookup(&value, "$.missing").is_none());
    }
}
