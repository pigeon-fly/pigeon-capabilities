//! The DigitalOcean API subset for the bounded runner health check, without I/O: the requests
//! to send, which requests the token may make, and how each answer reads. A Droplet is the
//! job's only when its id, its job name and the health-check tag all match.

use pigeon_kit::Problems;
use serde::Serialize;
use serde_json::{Value, json};

/// The Droplets API.
pub const API: &str = "https://api.digitalocean.com/v2/droplets";
/// The tag every health-check Droplet carries.
pub const TAG: &str = "pigeon-health-check";
const QUERY: &str = "?tag_name=pigeon-health-check&per_page=2&name=";
/// The region health checks run in.
pub const REGION: &str = "tor1";
/// The fixed Basic Droplet size.
pub const SIZE: &str = "s-2vcpu-4gb";
/// The image.
pub const IMAGE: &str = "ubuntu-24-04-x64";
/// What every job name starts with; 32 lowercase hex characters follow.
pub const NAME_PREFIX: &str = "pigeon-health-";

/// DigitalOcean's published hourly rate for the fixed size, in USD micros.
pub const USD_MICROS_PER_HOUR: u64 = 35_710;
const MILLIS_PER_HOUR: u64 = 3_600_000;

fn bad(why: impl Into<String>) -> Problems {
    crate::answer(why)
}

/// A compute cost estimate.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ComputeEstimate {
    /// How long the Droplet lived, or has lived so far.
    pub duration_ms: u64,
    /// Its cost, rounded up.
    pub estimated_usd_micros: u64,
    /// The rate used.
    pub usd_micros_per_hour: u64,
    /// Whether its deletion is confirmed; if not, the estimate runs to the observation.
    pub deletion_confirmed: bool,
}

/// Prorates the published rate from the recorded creation time. While deletion is unconfirmed,
/// the estimate runs through `observed_until_ms`.
pub fn compute_estimate(
    start_ms: u64,
    observed_until_ms: u64,
    confirmed_delete_ms: Option<u64>,
) -> Option<ComputeEstimate> {
    let duration_ms = confirmed_delete_ms
        .unwrap_or(observed_until_ms)
        .checked_sub(start_ms)?;
    let estimated_usd_micros = u64::try_from(
        (u128::from(duration_ms) * u128::from(USD_MICROS_PER_HOUR))
            .div_ceil(u128::from(MILLIS_PER_HOUR)),
    )
    .ok()?;
    Some(ComputeEstimate {
        duration_ms,
        estimated_usd_micros,
        usd_micros_per_hour: USD_MICROS_PER_HOUR,
        deletion_confirmed: confirmed_delete_ms.is_some(),
    })
}

/// Whether `name` is a job name: the prefix and 32 lowercase hex characters.
pub fn name_valid(name: &str) -> bool {
    name.strip_prefix(NAME_PREFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

/// A job name from 16 bytes of entropy.
pub fn job_name(entropy: &[u8; 32]) -> String {
    let hex: String = entropy[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("{NAME_PREFIX}{hex}")
}

fn droplet_id(path: &str) -> Option<u64> {
    let id = path.strip_prefix('/')?.parse::<u64>().ok()?;
    (id > 0 && path == format!("/{id}")).then_some(id)
}

/// Whether the health check's token may make this request: create, look up one job name, read
/// or delete one Droplet by id. Nothing else.
pub fn allowed(method: &str, url: &str) -> bool {
    let Some(path) = url.strip_prefix(API) else {
        return false;
    };
    match method {
        "POST" => path.is_empty(),
        "GET" => path.strip_prefix(QUERY).is_some_and(name_valid) || droplet_id(path).is_some(),
        "DELETE" => droplet_id(path).is_some(),
        _ => false,
    }
}

/// A request for the host to send; it adds `Authorization: Bearer <token>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Request {
    /// The method.
    pub method: &'static str,
    /// The full URL.
    pub url: String,
    /// The JSON body, or empty.
    pub body: String,
}

fn check(name: &str, id: Option<u64>) -> Result<(), Problems> {
    if !name_valid(name) || id == Some(0) {
        return Err(crate::invalid("invalid Droplet job identity"));
    }
    Ok(())
}

/// The request that creates the job's Droplet with `script` as its user data.
pub fn create(name: &str, script: &str) -> Result<Request, Problems> {
    check(name, None)?;
    let body = json!({
        "name": name,
        "region": REGION,
        "size": SIZE,
        "image": IMAGE,
        "tags": [TAG],
        "backups": false,
        "ipv6": false,
        "monitoring": false,
        "user_data": script,
    });
    Ok(Request {
        method: "POST",
        url: API.to_string(),
        body: body.to_string(),
    })
}

/// The request that looks the job's Droplet up by name.
pub fn lookup(name: &str) -> Result<Request, Problems> {
    check(name, None)?;
    Ok(Request {
        method: "GET",
        url: format!("{API}{QUERY}{name}"),
        body: String::new(),
    })
}

/// The request that reads one Droplet.
pub fn observe(name: &str, id: u64) -> Result<Request, Problems> {
    check(name, Some(id))?;
    Ok(Request {
        method: "GET",
        url: format!("{API}/{id}"),
        body: String::new(),
    })
}

/// The request that deletes one Droplet; send it only after [`observe`] found it present.
pub fn delete(name: &str, id: u64) -> Result<Request, Problems> {
    check(name, Some(id))?;
    Ok(Request {
        method: "DELETE",
        url: format!("{API}/{id}"),
        body: String::new(),
    })
}

fn identify(droplet: &Value, name: &str) -> Option<u64> {
    if droplet["name"].as_str() != Some(name)
        || !droplet["tags"]
            .as_array()?
            .iter()
            .any(|tag| tag.as_str() == Some(TAG))
    {
        return None;
    }
    droplet["id"].as_u64().filter(|id| *id > 0)
}

/// What a create answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "created", rename_all = "snake_case")]
pub enum Created {
    /// Made, with its id.
    Accepted {
        /// The Droplet's id.
        id: u64,
    },
    /// The provider surely refused it: nothing to reconcile.
    Rejected {
        /// The status.
        status: u16,
    },
    /// No safe result: reconcile by the job name and never send the create again.
    Unknown,
}

/// Reads a create's answer; `answered` is false when the transport failed.
pub fn read_create(answered: bool, status: u16, body: &str, name: &str) -> Created {
    if !answered || !name_valid(name) {
        return Created::Unknown;
    }
    match status {
        202 => match serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| identify(&v["droplet"], name))
        {
            Some(id) => Created::Accepted { id },
            None => Created::Unknown,
        },
        400 | 401 | 403 | 404 | 422 => Created::Rejected { status },
        _ => Created::Unknown,
    }
}

fn read(body: &str) -> Result<Value, Problems> {
    serde_json::from_str(body).map_err(|_| bad("DigitalOcean returned an invalid Droplet response"))
}

/// Reads a lookup's answer: the job's Droplet id, none, or a problem when it is not unique.
pub fn read_lookup(status: u16, body: &str, name: &str) -> Result<Option<u64>, Problems> {
    check(name, None)?;
    if status != 200 {
        return Err(bad(format!(
            "DigitalOcean Droplet lookup returned HTTP {status}"
        )));
    }
    let body = read(body)?;
    let rows = body["droplets"]
        .as_array()
        .ok_or_else(|| bad("missing DigitalOcean Droplet list"))?;
    if !body["links"]["pages"]["next"].is_null() {
        return Err(bad("DigitalOcean did not return a unique Droplet result"));
    }
    let mut matches = rows.iter().filter_map(|row| identify(row, name));
    let found = matches.next();
    if matches.next().is_some() {
        return Err(bad("DigitalOcean did not return a unique Droplet result"));
    }
    Ok(found)
}

/// A Droplet's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropletStatus {
    /// Being made.
    New,
    /// Running.
    Active,
    /// Off.
    Off,
    /// Archived.
    Archive,
    /// Anything else.
    Unknown,
}

/// What a read of one Droplet saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "presence", content = "status", rename_all = "snake_case")]
pub enum Observation {
    /// No such Droplet.
    Absent,
    /// It is there, in this status.
    Present(DropletStatus),
}

/// Reads one Droplet's answer. Status is answered only once the id, the job name and the tag
/// are confirmed.
pub fn read_observe(status: u16, body: &str, name: &str, id: u64) -> Result<Observation, Problems> {
    check(name, Some(id))?;
    match status {
        404 => Ok(Observation::Absent),
        200 => {
            let body = read(body)?;
            let droplet = &body["droplet"];
            if identify(droplet, name) != Some(id) {
                return Err(bad("DigitalOcean Droplet ownership could not be confirmed"));
            }
            let status = match droplet["status"].as_str() {
                Some("new") => DropletStatus::New,
                Some("active") => DropletStatus::Active,
                Some("off") => DropletStatus::Off,
                Some("archive") => DropletStatus::Archive,
                _ => DropletStatus::Unknown,
            };
            Ok(Observation::Present(status))
        }
        status => Err(bad(format!(
            "DigitalOcean Droplet lookup returned HTTP {status}"
        ))),
    }
}

/// Reads a delete's answer: requested, which a later read must confirm.
pub fn read_delete(status: u16) -> Result<(), Problems> {
    match status {
        204 | 404 => Ok(()),
        status => Err(bad(format!(
            "DigitalOcean Droplet delete returned HTTP {status}"
        ))),
    }
}
