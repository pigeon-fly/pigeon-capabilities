//! The settings engine (docs/design.md, "Declarations, the catalogue and spaces").
//!
//! A capability declares what a person may set as a list of [`OptionSpec`]s; [`validate`]
//! checks a value against them, and the approval runs it again before applying. Every problem
//! has an `options.*` code and sits at the field's dotted path (`mailboxes`, `routes.2.host`),
//! so a refusal lands on that field in the console and in an agent's answer.
//!
//! This is the engine of the platform's console options module, without its per-capability
//! entries, its drawer answers or its record plumbing: those belong to each capability's
//! declaration and to `spaces/catalogue`.
//!
//! ```
//! use pigeon_kit_options::{OptionSpec, mib, validate};
//! use serde_json::json;
//!
//! let specs = [
//!     OptionSpec::enumeration("mailboxes", &["all", "inbox", "chosen"]).default("all"),
//!     OptionSpec::bytes("max_message").default(mib(50)).max(mib(150)),
//! ];
//! assert!(validate(&specs, &json!({"mailboxes": "inbox", "max_message": "20 MiB"})).is_empty());
//! let p = validate(&specs, &json!({"mailboxes": "some", "max_message": "1 GiB"}));
//! assert_eq!(p.codes(), ["options.choice", "options.max"]);
//! ```
#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use pigeon_kit_env::parse_duration;
use pigeon_kit_problem::{Problem, Problems, codes, join_path};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `n` KiB in bytes.
pub const fn kib(n: u64) -> u64 {
    n * 1024
}
/// `n` MiB in bytes.
pub const fn mib(n: u64) -> u64 {
    n * 1024 * 1024
}
/// `n` GiB in bytes.
pub const fn gib(n: u64) -> u64 {
    n * 1024 * 1024 * 1024
}

/// One setting a capability takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OptionSpec {
    /// Its key in the settings object: lowercase letters, digits and `_`.
    pub name: String,
    /// What the console calls it; the name when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// One line under the field. For text with a pattern, what a valid value looks like.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(flatten)]
    pub kind: Kind,
    /// May be left unset. A bool, or an option with a default, is never missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// What an unset value means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// Shown, and checked, only while the option of this name is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_if: Option<String>,
    /// Never shown, logged, put in a problem's data or in a snapshot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

/// A choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// What a setting is. On the wire, flat in the spec with `"kind": "<name>"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// `true` or `false`; unset is `false` unless a default says otherwise.
    Bool,
    /// Text.
    String {
        /// A regular expression the whole text must match (`regex-lite` syntax, anchored).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        /// The longest value, in characters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_len: Option<u32>,
        /// Shown in a monospace face (ids, hosts).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mono: bool,
    },
    /// One of a set of choices.
    Enumeration {
        #[serde(default)]
        choices: Vec<Choice>,
        /// The host resolves the choices for the space (`sites`, `zones`, `members`); when
        /// set, `choices` is empty and any text is accepted here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Several of a set of choices: a list.
    Multi {
        #[serde(default)]
        choices: Vec<Choice>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
    /// A size in bytes: a whole number, or text such as `50 MiB` or `1.5 GB`.
    Bytes {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u64>,
    },
    /// A whole number, zero or more.
    Count {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u64>,
    },
    /// A duration: text such as `15m` or `30d`, or whole milliseconds. Bounds in milliseconds.
    Duration {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u64>,
    },
    /// A list of text, each item checked like [`Kind::String`].
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_len: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
    /// A table: a list of rows, or a map keyed by the `key` column. Each row is checked
    /// against `columns`; the `key` column's values are unique (ignoring case).
    Rows {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        map: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
        columns: Vec<OptionSpec>,
    },
}

impl Kind {
    /// The kind's name on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::String { .. } => "string",
            Kind::Enumeration { .. } => "enumeration",
            Kind::Multi { .. } => "multi",
            Kind::Bytes { .. } => "bytes",
            Kind::Count { .. } => "count",
            Kind::Duration { .. } => "duration",
            Kind::List { .. } => "list",
            Kind::Rows { .. } => "rows",
        }
    }
}

fn choices(values: &[&str]) -> Vec<Choice> {
    values
        .iter()
        .map(|v| Choice {
            value: (*v).to_owned(),
            label: String::new(),
        })
        .collect()
}

// Constructors and modifiers, for short declarations.
impl OptionSpec {
    /// An option of `kind`, required, labelled by its name.
    pub fn new(name: impl Into<String>, kind: Kind) -> Self {
        OptionSpec {
            name: name.into(),
            label: String::new(),
            hint: String::new(),
            kind,
            optional: false,
            default: None,
            shown_if: None,
            sensitive: false,
        }
    }

    /// `true` or `false`.
    pub fn bool(name: impl Into<String>) -> Self {
        Self::new(name, Kind::Bool)
    }

    /// Text.
    pub fn string(name: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::String {
                pattern: None,
                max_len: None,
                mono: false,
            },
        )
    }

    /// One of `values`.
    pub fn enumeration(name: impl Into<String>, values: &[&str]) -> Self {
        Self::new(
            name,
            Kind::Enumeration {
                choices: choices(values),
                source: None,
            },
        )
    }

    /// One of `(value, label)` pairs.
    pub fn choices(name: impl Into<String>, pairs: &[(&str, &str)]) -> Self {
        Self::new(
            name,
            Kind::Enumeration {
                choices: pairs
                    .iter()
                    .map(|(v, l)| Choice {
                        value: (*v).to_owned(),
                        label: (*l).to_owned(),
                    })
                    .collect(),
                source: None,
            },
        )
    }

    /// One of a list the host resolves for the space (`sites`, `zones`, `members`).
    pub fn resolved(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::Enumeration {
                choices: Vec::new(),
                source: Some(source.into()),
            },
        )
    }

    /// Several of `values`.
    pub fn multi(name: impl Into<String>, values: &[&str]) -> Self {
        Self::new(
            name,
            Kind::Multi {
                choices: choices(values),
                source: None,
                min_items: None,
                max_items: None,
            },
        )
    }

    /// A size in bytes.
    pub fn bytes(name: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::Bytes {
                min: None,
                max: None,
            },
        )
    }

    /// A whole number.
    pub fn count(name: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::Count {
                min: None,
                max: None,
            },
        )
    }

    /// A duration.
    pub fn duration(name: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::Duration {
                min: None,
                max: None,
            },
        )
    }

    /// A list of text.
    pub fn list(name: impl Into<String>) -> Self {
        Self::new(
            name,
            Kind::List {
                pattern: None,
                max_len: None,
                min_items: None,
                max_items: None,
            },
        )
    }

    /// A table of rows with `columns`.
    pub fn rows(name: impl Into<String>, columns: Vec<OptionSpec>) -> Self {
        Self::new(
            name,
            Kind::Rows {
                key: None,
                map: false,
                min_items: None,
                max_items: None,
                columns,
            },
        )
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn default(mut self, value: impl Into<Value>) -> Self {
        self.default = Some(value.into());
        self
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    pub fn shown_if(mut self, option: impl Into<String>) -> Self {
        self.shown_if = Some(option.into());
        self
    }

    pub fn sensitive(mut self) -> Self {
        self.sensitive = true;
        self
    }

    /// The text's pattern (string and list kinds; ignored otherwise).
    pub fn pattern(mut self, re: impl Into<String>) -> Self {
        let re = re.into();
        match &mut self.kind {
            Kind::String { pattern, .. } | Kind::List { pattern, .. } => *pattern = Some(re),
            _ => {}
        }
        self
    }

    /// Shown in a monospace face (string kind).
    pub fn mono(mut self) -> Self {
        if let Kind::String { mono, .. } = &mut self.kind {
            *mono = true;
        }
        self
    }

    /// The least value (bytes, count, duration in milliseconds) or the fewest items (multi,
    /// list, rows).
    pub fn min(mut self, n: u64) -> Self {
        let items = u32::try_from(n).unwrap_or(u32::MAX);
        match &mut self.kind {
            Kind::Bytes { min, .. } | Kind::Count { min, .. } | Kind::Duration { min, .. } => {
                *min = Some(n)
            }
            Kind::Multi { min_items, .. }
            | Kind::List { min_items, .. }
            | Kind::Rows { min_items, .. } => *min_items = Some(items),
            _ => {}
        }
        self
    }

    /// The greatest value (bytes, count, duration in milliseconds), the longest text (string),
    /// or the most items (multi, list, rows).
    pub fn max(mut self, n: u64) -> Self {
        let small = u32::try_from(n).unwrap_or(u32::MAX);
        match &mut self.kind {
            Kind::Bytes { max, .. } | Kind::Count { max, .. } | Kind::Duration { max, .. } => {
                *max = Some(n)
            }
            Kind::String { max_len, .. } => *max_len = Some(small),
            Kind::Multi { max_items, .. }
            | Kind::List { max_items, .. }
            | Kind::Rows { max_items, .. } => *max_items = Some(small),
            _ => {}
        }
        self
    }

    /// The longest item (list kind).
    pub fn max_len(mut self, n: u32) -> Self {
        match &mut self.kind {
            Kind::List { max_len, .. } | Kind::String { max_len, .. } => *max_len = Some(n),
            _ => {}
        }
        self
    }

    /// The column whose values are unique (rows kind).
    pub fn key(mut self, column: impl Into<String>) -> Self {
        if let Kind::Rows { key, .. } = &mut self.kind {
            *key = Some(column.into());
        }
        self
    }

    /// Rows as a map keyed by the key column (rows kind).
    pub fn map(mut self) -> Self {
        if let Kind::Rows { map, .. } = &mut self.kind {
            *map = true;
        }
        self
    }

    /// The label, or the name when there is none.
    pub fn title(&self) -> &str {
        if self.label.is_empty() {
            &self.name
        } else {
            &self.label
        }
    }

    /// Whether an unset value is a problem.
    pub fn required(&self) -> bool {
        !self.optional && self.default.is_none() && !matches!(self.kind, Kind::Bool)
    }
}

// ---------------------------------------------------------------------------------------------
// Values.
// ---------------------------------------------------------------------------------------------

/// The value at dotted `path` under `v` (`""`: `v` itself); null when absent. Array items by
/// index.
pub fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    if path.is_empty() {
        return v;
    }
    path.split('.')
        .try_fold(v, |v, key| match v {
            Value::Object(o) => o.get(key),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        })
        .unwrap_or(&NULL)
}

/// Whether `v` counts as set: not null, not an empty string, list or map, not `false`.
pub fn is_set(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    }
}

/// A rows value as rows: a list as it is; a map as its entries, each with its key as the
/// `key` column.
pub fn rows_of(value: &Value, key: &str, map: bool) -> Vec<Value> {
    match value {
        Value::Array(a) => a.clone(),
        Value::Object(o) if map => o
            .iter()
            .map(|(k, v)| {
                let mut row = v.as_object().cloned().unwrap_or_default();
                row.insert(key.to_string(), Value::String(k.clone()));
                Value::Object(row)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A value as text a pattern or choice checks: a string, or a number or bool written out.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A size: a whole number of bytes, or a number and a unit: `B`, `KB`, `MB`, `GB`, `TB`
/// (powers of 1000) or `KiB`, `MiB`, `GiB`, `TiB` (powers of 1024), as in `50 MiB`, `1.5 GB`.
/// `None` when it does not parse or is too large.
pub fn parse_bytes(s: &str) -> Option<u64> {
    let t = s.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (number, unit) = t.split_at(split);
    let mult: u128 = match unit.trim() {
        "" | "B" => 1,
        "KB" | "kB" => 1_000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        "TB" => 1_000_000_000_000,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        "TiB" => 1 << 40,
        _ => return None,
    };
    let (whole, frac) = match number.split_once('.') {
        Some((w, f)) => (w, f),
        None => (number, ""),
    };
    if whole.is_empty() || frac.contains('.') || frac.len() > 9 {
        return None;
    }
    let whole: u128 = whole.parse().ok()?;
    let frac_value: u128 = if frac.is_empty() {
        0
    } else {
        frac.parse().ok()?
    };
    let scale = 10u128.pow(u32::try_from(frac.len()).ok()?);
    let total = whole.checked_mul(mult)? + frac_value * mult / scale;
    u64::try_from(total).ok()
}

fn bytes_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => parse_bytes(s),
        _ => None,
    }
}

fn duration_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => parse_duration(s).ok().map(|d| d.as_ms()),
        _ => None,
    }
}

fn compile(pattern: &str) -> Result<regex_lite::Regex, String> {
    regex_lite::Regex::new(&format!("^(?:{pattern})$")).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// Validation.
// ---------------------------------------------------------------------------------------------

/// Checks `values` (an object of option name to value; null is an empty object) against
/// `specs`: names no spec declares, required options unset, and each set value against its
/// kind. Each problem is at the option's dotted path.
pub fn validate(specs: &[OptionSpec], values: &Value) -> Problems {
    let mut out = Problems::new();
    check_object(specs, values, "", &mut out);
    out
}

/// [`validate`], then the values with defaults filled in and sizes and durations as whole
/// numbers (bytes, milliseconds): what a capability reads once the settings are approved.
pub fn resolve(specs: &[OptionSpec], values: &Value) -> Result<Map<String, Value>, Problems> {
    validate(specs, values).check()?;
    let mut out = values.as_object().cloned().unwrap_or_default();
    for spec in specs {
        let current = out.get(&spec.name).cloned().unwrap_or(Value::Null);
        let value = if is_set(&current) {
            current
        } else if let Some(d) = &spec.default {
            d.clone()
        } else {
            continue;
        };
        let normal = match spec.kind {
            Kind::Bytes { .. } => bytes_of(&value).map(Value::from).unwrap_or(value),
            Kind::Duration { .. } => duration_of(&value).map(Value::from).unwrap_or(value),
            _ => value,
        };
        out.insert(spec.name.clone(), normal);
    }
    Ok(out)
}

/// `values` with every sensitive option's value replaced by `"[redacted]"`.
pub fn redact(specs: &[OptionSpec], values: &Value) -> Value {
    let mut v = values.clone();
    if let Value::Object(o) = &mut v {
        for spec in specs.iter().filter(|s| s.sensitive) {
            if let Some(slot) = o.get_mut(&spec.name) {
                *slot = Value::String("[redacted]".into());
            }
        }
    }
    v
}

fn check_object(specs: &[OptionSpec], values: &Value, prefix: &str, out: &mut Problems) {
    let empty = Map::new();
    let object = match values {
        Value::Null => &empty,
        Value::Object(o) => o,
        _ => {
            out.push(
                Problem::error(codes::options::TYPE, "the settings must be an object")
                    .at_path(prefix),
            );
            return;
        }
    };
    for key in object.keys() {
        if !specs.iter().any(|s| s.name == *key) {
            out.push(
                Problem::error(
                    codes::options::UNKNOWN,
                    format!("there is no setting `{key}`"),
                )
                .at_path(join_path(prefix, key))
                .with(
                    "known",
                    specs.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                ),
            );
        }
    }
    for spec in specs {
        if let Some(gate) = &spec.shown_if
            && !is_set(object.get(gate).unwrap_or(&Value::Null))
        {
            continue;
        }
        let value = object.get(&spec.name).unwrap_or(&Value::Null);
        check_one(spec, value, &join_path(prefix, &spec.name), out);
    }
}

fn check_one(spec: &OptionSpec, value: &Value, path: &str, out: &mut Problems) {
    let label = spec.title();
    let problem = |out: &mut Problems, code, path: &str, message: String| {
        out.push(Problem::error(code, message).at_path(path));
    };
    if !is_set(value) {
        // `false` is a bool's unset; a bool never goes missing.
        if spec.required() {
            problem(
                out,
                codes::options::REQUIRED,
                path,
                format!("{label} is required."),
            );
        }
        if !matches!(spec.kind, Kind::Bool) || value.is_boolean() || value.is_null() {
            return;
        }
    }
    let text_ok = |out: &mut Problems,
                   path: &str,
                   text: &str,
                   pattern: &Option<String>,
                   max_len: Option<u32>| {
        if let Some(max) = max_len
            && text.chars().count() > max as usize
        {
            out.push(
                Problem::error(
                    codes::options::TOO_LONG,
                    format!("{label} is longer than {max} characters."),
                )
                .at_path(path)
                .with("max", max),
            );
        }
        if let Some(p) = pattern {
            let ok = compile(p).is_ok_and(|re| re.is_match(text));
            if !ok {
                let shown = if spec.sensitive { "the value" } else { text };
                let message = if spec.hint.is_empty() {
                    format!("{label} is not valid: {shown}.")
                } else {
                    format!("{label} is not valid: {shown}. {}", spec.hint)
                };
                out.push(
                    Problem::error(codes::options::PATTERN, message)
                        .at_path(path)
                        .with("pattern", p.as_str()),
                );
            }
        }
    };
    let bounds = |out: &mut Problems,
                  n: u64,
                  min: Option<u64>,
                  max: Option<u64>,
                  shown: &dyn Fn(u64) -> String| {
        if let Some(lo) = min
            && n < lo
        {
            out.push(
                Problem::error(
                    codes::options::MIN,
                    format!("{label} is less than {}.", shown(lo)),
                )
                .at_path(path)
                .with("min", lo)
                .with("value", n),
            );
        }
        if let Some(hi) = max
            && n > hi
        {
            out.push(
                Problem::error(
                    codes::options::MAX,
                    format!("{label} is more than {}.", shown(hi)),
                )
                .at_path(path)
                .with("max", hi)
                .with("value", n),
            );
        }
    };
    let items = |out: &mut Problems, n: usize, min: Option<u32>, max: Option<u32>| {
        if let Some(lo) = min
            && n < lo as usize
        {
            out.push(
                Problem::error(
                    codes::options::REQUIRED,
                    format!("{label} needs at least {lo}."),
                )
                .at_path(path)
                .with("min", lo),
            );
        }
        if let Some(hi) = max
            && n > hi as usize
        {
            out.push(
                Problem::error(
                    codes::options::TOO_MANY,
                    format!("{label} has more than {hi}."),
                )
                .at_path(path)
                .with("max", hi),
            );
        }
    };
    match &spec.kind {
        Kind::Bool => {
            if !value.is_boolean() {
                problem(
                    out,
                    codes::options::TYPE,
                    path,
                    format!("{label} must be true or false."),
                );
            }
        }
        Kind::String {
            pattern, max_len, ..
        } => match value.as_str() {
            Some(text) => text_ok(out, path, text, pattern, *max_len),
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be text."),
            ),
        },
        Kind::Enumeration { choices, source } => match text_of(value) {
            Some(text) => {
                if source.is_none() && !choices.iter().any(|c| c.value == text) {
                    out.push(
                        Problem::error(
                            codes::options::CHOICE,
                            format!("{label} cannot be {text}."),
                        )
                        .at_path(path)
                        .with(
                            "choices",
                            choices.iter().map(|c| c.value.clone()).collect::<Vec<_>>(),
                        ),
                    );
                }
            }
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be text."),
            ),
        },
        Kind::Multi {
            choices,
            source,
            min_items,
            max_items,
        } => match value.as_array() {
            Some(list) => {
                items(out, list.len(), *min_items, *max_items);
                let mut seen = BTreeSet::new();
                for (i, item) in list.iter().enumerate() {
                    let item_path = join_path(path, &i.to_string());
                    let text = text_of(item);
                    let ok = match &text {
                        None => false,
                        Some(t) => source.is_some() || choices.iter().any(|c| c.value == *t),
                    };
                    let shown = text.clone().unwrap_or_default();
                    if !ok {
                        problem(
                            out,
                            codes::options::CHOICE,
                            &item_path,
                            format!("{label} cannot include {shown}."),
                        );
                    } else if !seen.insert(shown.clone()) {
                        problem(
                            out,
                            codes::options::DUPLICATE,
                            &item_path,
                            format!("{label}: {shown} appears more than once."),
                        );
                    }
                }
            }
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be a list."),
            ),
        },
        Kind::Bytes { min, max } => match bytes_of(value) {
            Some(n) => bounds(out, n, *min, *max, &human_bytes),
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be a size, such as 50 MiB."),
            ),
        },
        Kind::Count { min, max } => match value.as_u64() {
            Some(n) => bounds(out, n, *min, *max, &|n| n.to_string()),
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be a whole number."),
            ),
        },
        Kind::Duration { min, max } => match duration_of(value) {
            Some(n) => bounds(out, n, *min, *max, &|n| {
                pigeon_kit_env::Duration::from_ms(n).to_string()
            }),
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be a duration, such as 15m or 30d."),
            ),
        },
        Kind::List {
            pattern,
            max_len,
            min_items,
            max_items,
        } => match value.as_array() {
            Some(list) => {
                items(out, list.len(), *min_items, *max_items);
                for (i, item) in list.iter().enumerate() {
                    let item_path = join_path(path, &i.to_string());
                    match item.as_str() {
                        Some(text) => text_ok(out, &item_path, text, pattern, *max_len),
                        None => problem(
                            out,
                            codes::options::TYPE,
                            &item_path,
                            format!("{label} must be a list of text."),
                        ),
                    }
                }
            }
            None => problem(
                out,
                codes::options::TYPE,
                path,
                format!("{label} must be a list."),
            ),
        },
        Kind::Rows {
            key,
            map,
            min_items,
            max_items,
            columns,
        } => {
            let shaped = if *map {
                value.is_object()
            } else {
                value.is_array()
            };
            if !shaped {
                let shape = if *map { "a map" } else { "a list" };
                problem(
                    out,
                    codes::options::TYPE,
                    path,
                    format!("{label} must be {shape}."),
                );
                return;
            }
            let key_name = key.as_deref().unwrap_or("");
            let rows = rows_of(value, key_name, *map);
            items(out, rows.len(), *min_items, *max_items);
            let mut seen = BTreeSet::new();
            for (i, row) in rows.iter().enumerate() {
                let row_path = join_path(path, &i.to_string());
                if !key_name.is_empty()
                    && let Some(k) = text_of(at(row, key_name))
                    && !seen.insert(k.to_ascii_lowercase())
                {
                    problem(
                        out,
                        codes::options::DUPLICATE,
                        &join_path(&row_path, key_name),
                        format!("{label}: {k} appears more than once."),
                    );
                }
                check_object(columns, row, &row_path, out);
            }
        }
    }
}

/// `52428800` as `50 MiB`; exact sizes keep their unit, others are bytes.
pub fn human_bytes(n: u64) -> String {
    for (unit, size) in [
        ("TiB", 1u64 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if n >= size && n % size == 0 {
            return format!("{} {unit}", n / size);
        }
    }
    format!("{n} B")
}

/// What is wrong with the specs themselves (`options.spec`): names that are not
/// `[a-z][a-z0-9_]*` or appear twice, patterns that do not compile, empty choices, bounds the
/// wrong way round, a `shown_if` naming no other option, and defaults their own spec refuses.
/// `declare::check` runs it on every declaration.
pub fn check_specs(specs: &[OptionSpec]) -> Problems {
    let mut out = Problems::new();
    check_specs_at(specs, "options", &mut out);
    out
}

fn valid_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn check_specs_at(specs: &[OptionSpec], prefix: &str, out: &mut Problems) {
    let mut names = BTreeSet::new();
    for (i, spec) in specs.iter().enumerate() {
        let at = format!("{prefix}.{i}");
        let mut bad = |message: String| {
            out.push(Problem::error(codes::options::SPEC, message).at_path(at.clone()));
        };
        if !valid_name(&spec.name) {
            bad(format!(
                "`{}` is not an option's name: lowercase letters, digits and `_`",
                spec.name
            ));
        }
        if !names.insert(spec.name.as_str()) {
            bad(format!("the option `{}` is declared twice", spec.name));
        }
        if let Some(gate) = &spec.shown_if
            && (gate == &spec.name || !specs.iter().any(|s| &s.name == gate))
        {
            bad(format!(
                "`{}` is shown if `{gate}`, which is no other option",
                spec.name
            ));
        }
        match &spec.kind {
            Kind::String { pattern, .. } | Kind::List { pattern, .. } => {
                if let Some(p) = pattern
                    && let Err(e) = compile(p)
                {
                    bad(format!(
                        "the pattern of `{}` does not compile: {e}",
                        spec.name
                    ));
                }
            }
            Kind::Enumeration { choices, source }
            | Kind::Multi {
                choices, source, ..
            } => {
                if choices.is_empty() && source.is_none() {
                    bad(format!("`{}` has no choices", spec.name));
                }
                let mut seen = BTreeSet::new();
                if choices.iter().any(|c| !seen.insert(&c.value)) {
                    bad(format!("`{}` lists a choice twice", spec.name));
                }
            }
            Kind::Rows { key, columns, .. } => {
                if let Some(k) = key
                    && !columns.iter().any(|c| &c.name == k)
                {
                    bad(format!("the key `{k}` of `{}` is no column", spec.name));
                }
                check_specs_at(columns, &format!("{at}.columns"), out);
            }
            _ => {}
        }
        let (lo, hi) = match &spec.kind {
            Kind::Bytes { min, max } | Kind::Count { min, max } | Kind::Duration { min, max } => {
                (*min, *max)
            }
            Kind::Multi {
                min_items,
                max_items,
                ..
            }
            | Kind::List {
                min_items,
                max_items,
                ..
            }
            | Kind::Rows {
                min_items,
                max_items,
                ..
            } => (min_items.map(u64::from), max_items.map(u64::from)),
            _ => (None, None),
        };
        if let (Some(lo), Some(hi)) = (lo, hi)
            && lo > hi
        {
            out.push(
                Problem::error(
                    codes::options::SPEC,
                    format!("the least value of `{}` is above its greatest", spec.name),
                )
                .at_path(at.clone()),
            );
        }
        if let Some(d) = &spec.default {
            let mut lone = spec.clone();
            lone.shown_if = None;
            let mut found = Problems::new();
            check_one(&lone, d, "default", &mut found);
            for p in found {
                out.push(
                    Problem::error(
                        codes::options::SPEC,
                        format!("the default of `{}` is refused: {}", spec.name, p.message),
                    )
                    .at_path(format!("{at}.default")),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn specs() -> Vec<OptionSpec> {
        vec![
            OptionSpec::enumeration("mailboxes", &["all", "inbox", "chosen"]).default("all"),
            OptionSpec::list("chosen")
                .pattern("[A-Za-z0-9 /_.-]+")
                .max(3)
                .shown_if("chosen_on"),
            OptionSpec::bool("chosen_on"),
            OptionSpec::bytes("max_message")
                .default(mib(50))
                .max(mib(150)),
            OptionSpec::duration("pause").min(1_000).optional(),
            OptionSpec::count("parallel").min(1).max(8).optional(),
            OptionSpec::string("bucket")
                .pattern("[a-z0-9][a-z0-9-]{1,61}[a-z0-9]")
                .hint("Lowercase letters, digits and dashes.")
                .max(63),
            OptionSpec::multi("tools", &["read", "list"])
                .min(1)
                .optional(),
            OptionSpec::string("key")
                .sensitive()
                .optional()
                .pattern("k_[a-z]+"),
            OptionSpec::rows(
                "redirects",
                vec![
                    OptionSpec::string("host"),
                    OptionSpec::choices("status", &[("301", "Permanent"), ("302", "Found")])
                        .default("301"),
                ],
            )
            .key("host")
            .optional()
            .max(2),
        ]
    }

    #[test]
    fn the_specs_are_sound() {
        assert!(
            check_specs(&specs()).is_empty(),
            "{}",
            check_specs(&specs())
        );
    }

    #[test]
    fn a_good_value_passes_and_resolves() {
        let v = json!({
            "bucket": "example-source-bucket",
            "max_message": "20 MiB",
            "pause": "15m",
            "redirects": [{"host": "example.test", "status": 302}],
        });
        assert!(
            validate(&specs(), &v).is_empty(),
            "{}",
            validate(&specs(), &v)
        );
        let r = resolve(&specs(), &v).unwrap();
        assert_eq!(r["mailboxes"], "all");
        assert_eq!(r["max_message"], mib(20));
        assert_eq!(r["pause"], 900_000);
    }

    #[test]
    fn each_kind_refuses_at_its_path() {
        let v = json!({
            "mailboxes": "some",
            "max_message": "1 GiB",
            "pause": "10ms",
            "parallel": 9,
            "bucket": "Not_A_Bucket",
            "tools": ["read", "write", "read"],
            "key": "secret-value",
            "redirects": [{"host": "a.test"}, {"host": "A.test", "extra": 1}, {"host": "b.test"}],
            "surprise": true,
        });
        let p = validate(&specs(), &v);
        let got: Vec<(String, String)> = p
            .iter()
            .map(|p| {
                let at = match &p.at {
                    Some(pigeon_kit_problem::Location::Path(s)) => s.clone(),
                    _ => String::new(),
                };
                (p.code.to_string(), at)
            })
            .collect();
        let want = [
            ("options.unknown", "surprise"),
            ("options.choice", "mailboxes"),
            ("options.max", "max_message"),
            ("options.min", "pause"),
            ("options.max", "parallel"),
            ("options.pattern", "bucket"),
            ("options.choice", "tools.1"),
            ("options.duplicate", "tools.2"),
            ("options.pattern", "key"),
            ("options.too_many", "redirects"),
            ("options.duplicate", "redirects.1.host"),
            ("options.unknown", "redirects.1.extra"),
        ];
        let want: Vec<(String, String)> = want
            .iter()
            .map(|(c, a)| ((*c).to_owned(), (*a).to_owned()))
            .collect();
        assert_eq!(got, want);
        let key = p
            .iter()
            .find(|p| p.at == Some(pigeon_kit_problem::Location::path("key")))
            .unwrap();
        assert!(
            !key.message.contains("secret-value"),
            "sensitive values never shown"
        );
    }

    #[test]
    fn required_and_gates() {
        let p = validate(&specs(), &json!({}));
        assert_eq!(p.codes(), ["options.required"], "only the bucket");
        let gated = json!({"bucket": "abc", "chosen_on": true, "chosen": ["INBOX", "a\nb"]});
        let p = validate(&specs(), &gated);
        assert_eq!(p.codes(), ["options.pattern"]);
        assert!(
            validate(&specs(), &json!({"bucket": "abc", "chosen": [1]})).is_empty(),
            "hidden"
        );
        assert_eq!(
            validate(&specs(), &json!([1])).codes(),
            ["options.type"],
            "settings are an object"
        );
        assert_eq!(
            validate(&specs(), &json!({"bucket": "abc", "chosen_on": "yes"})).codes(),
            ["options.required", "options.type"]
        );
    }

    #[test]
    fn bad_specs() {
        let bad = vec![
            OptionSpec::string("Bad"),
            OptionSpec::string("dup"),
            OptionSpec::string("dup"),
            OptionSpec::string("re").pattern("("),
            OptionSpec::enumeration("empty", &[]),
            OptionSpec::count("range").min(5).max(1),
            OptionSpec::count("deflt").max(3).default(4),
            OptionSpec::bool("gated").shown_if("nothing"),
            OptionSpec::rows("rows", vec![OptionSpec::string("a")]).key("b"),
        ];
        let p = check_specs(&bad);
        assert_eq!(p.len(), 8, "{p}");
        assert!(p.iter().all(|p| p.code == "options.spec"));
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_bytes("50 MiB"), Some(mib(50)));
        assert_eq!(parse_bytes("1.5 GB"), Some(1_500_000_000));
        assert_eq!(parse_bytes("1024"), Some(1024));
        assert_eq!(parse_bytes("500GB"), Some(500_000_000_000));
        for bad in ["", "MiB", "1.2.3 GB", "5 XB", "-1"] {
            assert_eq!(parse_bytes(bad), None, "{bad}");
        }
        assert_eq!(human_bytes(mib(150)), "150 MiB");
        assert_eq!(human_bytes(1000), "1000 B");
    }

    #[test]
    fn wire_form() {
        let s = OptionSpec::bytes("max_message")
            .default(mib(50))
            .max(mib(150));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v,
            json!({"name": "max_message", "kind": "bytes", "max": 157286400, "default": 52428800})
        );
        assert_eq!(serde_json::from_value::<OptionSpec>(v).unwrap(), s);
        let r = redact(&specs(), &json!({"key": "k_abc", "bucket": "b"}));
        assert_eq!(r, json!({"key": "[redacted]", "bucket": "b"}));
    }

    /// The fixture cases: each a list of specs, a value and the codes expected.
    #[test]
    fn fixtures() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../fixtures/validate.json")).unwrap();
        for case in cases {
            let specs: Vec<OptionSpec> = serde_json::from_value(case["specs"].clone()).unwrap();
            assert!(check_specs(&specs).is_empty(), "{}", case["name"]);
            let p = validate(&specs, &case["values"]);
            let want: Vec<String> = serde_json::from_value(case["codes"].clone()).unwrap();
            assert_eq!(p.codes(), want, "{}", case["name"]);
        }
    }
}
