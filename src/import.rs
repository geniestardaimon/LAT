// Scenario importers: HAR and OpenAPI to LAT scenario JSON.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

use crate::form::is_sensitive_header;
use crate::paths;

/// Maximum size of an imported document.
use crate::limits::MAX_IMPORT_BYTES;
/// Entries read from a document before deduplication, so a huge file cannot be
/// materialised in memory first.
use crate::limits::MAX_IMPORT_ENTRIES;
/// Maximum number of steps a single import may produce.
use crate::limits::MAX_IMPORT_STEPS;

/// Options shared by both importers.
#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Emit `expect` blocks from recorded response statuses (HAR only).
    pub with_checks: bool,
    /// Keep credential-bearing headers (Authorization, Cookie, API keys).
    pub keep_headers: bool,
    /// Keep recorded request bodies; off by default because they often carry
    /// passwords and API tokens.
    pub keep_body: bool,
}

struct Step {
    name: String,
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Option<String>,
    status: Option<u16>,
    weight: u32,
}

impl Step {
    fn key(&self) -> (String, String, String) {
        (
            self.method.clone(),
            self.path.clone(),
            self.body.clone().unwrap_or_default(),
        )
    }

    fn to_json(&self, options: &Options) -> Value {
        let mut object = Map::new();
        object.insert("name".into(), json!(self.name));
        object.insert("method".into(), json!(self.method));
        object.insert("path".into(), json!(self.path));
        if !self.headers.is_empty() {
            object.insert("headers".into(), json!(self.headers));
        }
        if options.keep_body {
            if let Some(body) = &self.body {
                object.insert("body".into(), json!(body));
            }
        }
        object.insert("weight".into(), json!(self.weight));
        if options.with_checks {
            if let Some(status) = self.status {
                object.insert("expect".into(), json!({ "status": [status] }));
            }
        }
        Value::Object(object)
    }
}

fn finish(steps: Vec<Step>, name: &str, options: &Options) -> Result<String> {
    if steps.is_empty() {
        bail!("the document contains no importable requests");
    }
    if steps.len() > MAX_IMPORT_STEPS {
        bail!("the document imports more than {MAX_IMPORT_STEPS} steps");
    }
    let steps: Vec<Value> = steps.iter().map(|step| step.to_json(options)).collect();
    let document = json!({ "name": name, "steps": steps });
    Ok(serde_json::to_string_pretty(&document)?)
}

fn dedupe(steps: Vec<Step>) -> Vec<Step> {
    let mut unique: Vec<Step> = Vec::with_capacity(steps.len());
    let mut index: BTreeMap<(String, String, String), usize> = BTreeMap::new();
    for step in steps {
        match index.get(&step.key()) {
            Some(position) => unique[*position].weight += 1,
            None => {
                index.insert(step.key(), unique.len());
                unique.push(step);
            }
        }
    }
    unique
}

fn header_allowed(name: &str, options: &Options) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "host" | "content-length" | "connection" | "transfer-encoding" | "accept-encoding"
    ) {
        return false;
    }
    if !options.keep_headers && is_sensitive_header(&lower) {
        return false;
    }
    true
}

fn path_of(url: &str, origin: Option<&str>) -> String {
    match (
        url::Url::parse(url),
        origin.and_then(|origin| url::Url::parse(origin).ok()),
    ) {
        (Ok(parsed), Some(base)) if parsed.origin() == base.origin() => {
            let mut path = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                path.push('?');
                path.push_str(query);
            }
            path
        }
        _ => url.to_owned(),
    }
}

/// Reads a document from disk with the shared size cap.
pub fn read_document(path: &Path) -> Result<Vec<u8>> {
    let text = paths::read_limited(path, MAX_IMPORT_BYTES)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text.into_bytes())
}

/// Converts a HAR export into a LAT scenario document.
pub fn from_har(bytes: &[u8], options: &Options) -> Result<String> {
    let document: Value = serde_json::from_slice(bytes).context("invalid HAR JSON")?;
    let entries = document
        .pointer("/log/entries")
        .and_then(Value::as_array)
        .context("HAR file has no log.entries array")?;

    let origin = entries
        .iter()
        .find_map(|entry| entry.pointer("/request/url").and_then(Value::as_str))
        .and_then(|url| url::Url::parse(url).ok())
        .map(|url| url.origin().ascii_serialization());
    let origin = origin.as_deref();

    let mut steps = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        let request = &entry["request"];
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let Some(url) = request.get("url").and_then(Value::as_str) else {
            continue;
        };
        let mut headers = BTreeMap::new();
        if let Some(list) = request.get("headers").and_then(Value::as_array) {
            for header in list {
                let (Some(name), Some(value)) = (
                    header.get("name").and_then(Value::as_str),
                    header.get("value").and_then(Value::as_str),
                ) else {
                    continue;
                };
                if header_allowed(name, options) {
                    headers.insert(name.to_owned(), value.to_owned());
                }
            }
        }
        let body = request
            .pointer("/postData/text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let status = entry
            .pointer("/response/status")
            .and_then(Value::as_u64)
            .filter(|status| (100..600).contains(status))
            .map(|status| status as u16);
        let path = path_of(url, origin);
        if steps.len() >= MAX_IMPORT_ENTRIES {
            bail!("the document contains more than {MAX_IMPORT_ENTRIES} requests");
        }
        steps.push(Step {
            name: format!("{method} {}", truncate(&path, 60)),
            method,
            path,
            headers,
            body,
            status,
            weight: 1,
        });
        let _ = position;
    }
    let steps = dedupe(steps);
    finish(steps, "imported from HAR", options)
}

/// Converts an OpenAPI 3 document into a LAT scenario document.
pub fn from_openapi(bytes: &[u8], options: &Options) -> Result<String> {
    let document: Value = serde_json::from_slice(bytes).context("invalid OpenAPI JSON")?;
    let paths = document
        .get("paths")
        .and_then(Value::as_object)
        .context("OpenAPI document has no paths object")?;

    let mut steps = Vec::new();
    for (path, item) in paths {
        let Some(operations) = item.as_object() else {
            continue;
        };
        let shared = item.get("parameters").and_then(Value::as_array);
        for (method, operation) in operations {
            if !matches!(
                method.as_str(),
                "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
            ) {
                continue;
            }
            let rendered = render_path(path, operation.get("parameters"), shared);
            let body = operation
                .pointer("/requestBody/content/application~1json/example")
                .or_else(|| {
                    operation.pointer("/requestBody/content/application~1json/schema/example")
                })
                .map(|value| value.to_string());
            let name = operation
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{} {}", method.to_ascii_uppercase(), rendered));
            if steps.len() >= MAX_IMPORT_ENTRIES {
                bail!("the document imports more than {MAX_IMPORT_ENTRIES} operations");
            }
            steps.push(Step {
                name: truncate(&name, 80),
                method: method.to_ascii_uppercase(),
                path: rendered,
                headers: BTreeMap::new(),
                body,
                status: None,
                weight: 1,
            });
        }
    }
    finish(steps, "imported from OpenAPI", options)
}

fn render_path(path: &str, local: Option<&Value>, shared: Option<&Vec<Value>>) -> String {
    let mut rendered = path.to_owned();
    for list in [local.and_then(Value::as_array), shared]
        .into_iter()
        .flatten()
    {
        for parameter in list {
            if parameter.get("in").and_then(Value::as_str) != Some("path") {
                continue;
            }
            let Some(name) = parameter.get("name").and_then(Value::as_str) else {
                continue;
            };
            let value = parameter
                .get("example")
                .or_else(|| parameter.pointer("/schema/example"))
                .or_else(|| parameter.pointer("/schema/default"))
                .map(|value| match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "1".to_owned());
            rendered = rendered.replace(&format!("{{{name}}}"), &value);
        }
    }
    rendered
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let cut: String = text.chars().take(limit).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAR: &str = r#"{
      "log": { "entries": [
        { "request": { "method": "GET", "url": "https://api.test/items?page=1",
            "headers": [ {"name": "Accept", "value": "application/json"},
                         {"name": "Authorization", "value": "Bearer t"} ] },
          "response": { "status": 200 } },
        { "request": { "method": "GET", "url": "https://api.test/items?page=1",
            "headers": [] }, "response": { "status": 200 } },
        { "request": { "method": "POST", "url": "https://api.test/items",
            "headers": [], "postData": { "text": "{\"a\":1}" } },
          "response": { "status": 201 } }
      ] } }"#;

    #[test]
    fn imports_har_and_merges_repeats() {
        let options = Options::default();
        let scenario = from_har(HAR.as_bytes(), &options).unwrap();
        let document: Value = serde_json::from_str(&scenario).unwrap();
        let steps = document["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0]["path"], "/items?page=1");
        assert_eq!(steps[0]["weight"], 2);
        assert!(steps[0]["headers"].get("Authorization").is_none());
        assert!(
            steps[1].get("body").is_none(),
            "request bodies must be stripped unless --keep-body"
        );
    }

    #[test]
    fn har_checks_are_opt_in() {
        let options = Options {
            with_checks: true,
            keep_headers: true,
            keep_body: true,
        };
        let scenario = from_har(HAR.as_bytes(), &options).unwrap();
        let document: Value = serde_json::from_str(&scenario).unwrap();
        assert_eq!(document["steps"][0]["expect"]["status"][0], 200);
        assert_eq!(document["steps"][0]["headers"]["Authorization"], "Bearer t");
        assert_eq!(document["steps"][1]["body"], "{\"a\":1}");
    }

    #[test]
    fn imports_openapi_operations() {
        let document = r#"{
          "openapi": "3.0.0",
          "paths": {
            "/items/{id}": {
              "get": { "summary": "read item",
                "parameters": [ { "in": "path", "name": "id", "example": 7 } ] },
              "delete": { "parameters": [ { "in": "path", "name": "id" } ] },
              "parameters": [ { "in": "query", "name": "x" } ]
            }
          }
        }"#;
        let scenario = from_openapi(document.as_bytes(), &Options::default()).unwrap();
        let parsed: Value = serde_json::from_str(&scenario).unwrap();
        let steps = parsed["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        let get = steps
            .iter()
            .find(|step| step["method"] == "GET")
            .expect("GET step");
        let delete = steps
            .iter()
            .find(|step| step["method"] == "DELETE")
            .expect("DELETE step");
        assert_eq!(get["path"], "/items/7");
        assert_eq!(get["name"], "read item");
        assert_eq!(delete["path"], "/items/1");
    }
}
