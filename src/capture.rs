use anyhow::{bail, Context, Result};
use regex::Regex;
use std::collections::BTreeMap;

/// Variables captured during a run, keyed by name.
pub type Vars = BTreeMap<String, String>;

#[derive(Debug, Clone)]
pub enum Source {
    Json(String),
    Regex(Regex),
    Header(String),
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub name: String,
    pub source: Source,
}

impl Capture {
    pub fn compile(name: &str, spec: &str) -> Result<Self> {
        if !valid_name(name) {
            bail!("capture name {name:?} must match [A-Za-z_][A-Za-z0-9_]*");
        }
        let (kind, rest) = spec.split_once(':').with_context(|| {
            format!("capture {name} must look like json:<path>, regex:<pattern> or header:<name>")
        })?;
        let source = match kind.trim().to_ascii_lowercase().as_str() {
            "json" => {
                let path = rest.trim();
                if !path.starts_with('$') {
                    bail!("capture {name} json path must start with $");
                }
                Source::Json(path.to_owned())
            }
            "regex" => Source::Regex(
                Regex::new(rest).with_context(|| format!("capture {name} has an invalid regex"))?,
            ),
            "header" => Source::Header(rest.trim().to_ascii_lowercase()),
            other => bail!("capture {name} has unknown source {other:?}"),
        };
        Ok(Self {
            name: name.to_owned(),
            source,
        })
    }

    pub fn extract(&self, headers: &hyper::HeaderMap, body: &[u8]) -> Result<String> {
        let mut parsed: Option<serde_json::Value> = None;
        self.extract_with(headers, body, &mut parsed)
    }

    /// Extracts from a response, reusing an already parsed JSON body so a set of
    /// captures reads the document once.
    pub fn extract_with(
        &self,
        headers: &hyper::HeaderMap,
        body: &[u8],
        parsed: &mut Option<serde_json::Value>,
    ) -> Result<String> {
        match &self.source {
            Source::Json(path) => {
                if parsed.is_none() {
                    *parsed = Some(serde_json::from_slice(body).with_context(|| {
                        format!("capture {} needs a JSON response body", self.name)
                    })?);
                }
                let value = parsed.as_ref().expect("the body was parsed");
                let found = crate::check::lookup(value, path)
                    .with_context(|| format!("capture {} found nothing at {path}", self.name))?;
                Ok(match found {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
            }
            Source::Regex(pattern) => {
                let text = String::from_utf8_lossy(body);
                let found = pattern
                    .captures(&text)
                    .with_context(|| format!("capture {} matched nothing", self.name))?;
                let selected = found.get(1).or_else(|| found.get(0));
                selected
                    .map(|group| group.as_str().to_owned())
                    .with_context(|| format!("capture {} matched nothing", self.name))
            }
            Source::Header(name) => {
                let value = headers
                    .get(name.as_str())
                    .with_context(|| format!("capture {} found no {name} header", self.name))?;
                let text = value
                    .to_str()
                    .with_context(|| format!("capture {} header is not text", self.name))?;
                Ok(text.to_owned())
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Replace `${name}` placeholders with captured values, leaving unknown ones untouched.
/// Percent-encodes a value for use inside one URL path segment.
fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Like [`substitute`], but encodes every captured value as one path segment
/// so a captured `a/b` cannot change the path structure.
pub fn substitute_path(template: &str, vars: &Vars) -> String {
    if vars.is_empty() || !template.contains("${") {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match vars.get(name) {
                    Some(value) => out.push_str(&encode_segment(value)),
                    None => {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn substitute(template: &str, vars: &Vars) -> String {
    if vars.is_empty() || !template.contains("${") {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match vars.get(name) {
                    Some(value) => out.push_str(value),
                    None => {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_substitution_encodes_each_segment() {
        let mut vars = Vars::new();
        vars.insert("id".to_owned(), "a/b c".to_owned());
        assert_eq!(substitute_path("/items/${id}", &vars), "/items/a%2Fb%20c");
        assert_eq!(substitute("/items/${id}", &vars), "/items/a/b c");
    }

    #[test]
    fn compiles_and_extracts_sources() {
        let json = Capture::compile("token", "json:$.data.token").unwrap();
        let body = br#"{"data":{"token":"abc123"}}"#;
        assert_eq!(
            json.extract(&hyper::HeaderMap::new(), body).unwrap(),
            "abc123"
        );

        let regex = Capture::compile("order", r"regex:order=(\d+)").unwrap();
        assert_eq!(
            regex
                .extract(&hyper::HeaderMap::new(), b"id=7 order=42 done")
                .unwrap(),
            "42"
        );

        let header = Capture::compile("sid", "header:X-Session").unwrap();
        let mut map = hyper::HeaderMap::new();
        map.insert("x-session", "s-1".parse().unwrap());
        assert_eq!(header.extract(&map, b"").unwrap(), "s-1");
    }

    #[test]
    fn rejects_bad_capture_specs() {
        assert!(Capture::compile("1bad", "json:$.a").is_err());
        assert!(Capture::compile("ok", "json:token").is_err());
        assert!(Capture::compile("ok", "regex:(").is_err());
        assert!(Capture::compile("ok", "cookie:session").is_err());
    }

    #[test]
    fn substitutes_known_variables_only() {
        let mut vars = Vars::new();
        vars.insert("id".to_owned(), "42".to_owned());
        assert_eq!(substitute("/item/${id}", &vars), "/item/42");
        assert_eq!(substitute("/item/${missing}", &vars), "/item/${missing}");
        assert_eq!(substitute("/plain", &vars), "/plain");
    }
}
