//! Containers a Worker's Durable Object starts by itself (Cloudflare's `durable_object`
//! scheduling): the image made ready in the account's registry, the object's namespace, and
//! the container application over it. The calls are those `wrangler` 4.177.0 makes for the
//! same configuration; the container's trial deployed with it (`containers/media/README.md`).

use pigeon_kit::Problems;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::answer::{Call, List, done, optional, required};
use crate::http::{Body, Method, Request, seg};
use crate::{Account, answer};

/// Cloudflare's own registry; an account's images are under its id.
pub const REGISTRY: &str = "registry.cloudflare.com";

/// The name an upload gives the one image a class may start (the Worker finds it by digest).
pub const IMAGE_NAME: &str = "tools";

/// How long the run waits between asking whether an image is ready, and how often it asks: at
/// most five minutes, well within the run's lock and its token's life.
pub const PREPARE_WAIT_MS: u64 = 5_000;
pub const PREPARE_TRIES: usize = 60;

/// A container a Worker's upload names: the Durable Object class that starts it, the
/// application's name and the image, in full.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub class: String,
    pub image: String,
}

impl Container {
    /// As the upload's metadata names it.
    pub fn metadata(&self) -> Value {
        json!({"name": self.name, "class_name": self.class, "images": {IMAGE_NAME: self.image}})
    }
}

/// Whether an image can be started yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prepared {
    Ready,
    Pending,
}

#[derive(Deserialize)]
struct Preparation {
    status: String,
    #[serde(default)]
    reason: Option<String>,
}

/// A Durable Object namespace in the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Namespace {
    pub id: String,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub class: Option<String>,
    /// Set for a preview's or a dispatched Worker's namespace: never the Worker's own.
    #[serde(default)]
    pub preview: Option<Value>,
    #[serde(default)]
    pub dispatch_namespace: Option<String>,
}

impl Namespace {
    /// Whether it is `script`'s own namespace of `class`.
    pub fn is(&self, script: &str, class: &str) -> bool {
        self.script.as_deref() == Some(script)
            && self.class.as_deref() == Some(class)
            && self.preview.is_none()
            && self.dispatch_namespace.is_none()
    }
}

/// A container application: under this scheduling its id is its namespace's.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Application {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub scheduling_policy: Option<String>,
}

const POLICY: &str = "durable_object";

impl Application {
    /// Refused unless it is the one a Durable Object of `namespace` schedules.
    pub fn check(&self, namespace: &str) -> Result<(), Problems> {
        if self.id == namespace && self.scheduling_policy.as_deref() == Some(POLICY) {
            return Ok(());
        }
        Err(crate::invalid(format!(
            "the container application {} over this Durable Object is not one it schedules \
             itself: delete it in the dashboard, then propose again",
            self.name
        )))
    }
}

impl Account {
    /// `image` (`<repository>@sha256:<digest>`) as this account's registry names it.
    pub fn image(&self, image: &str) -> String {
        format!("{REGISTRY}/{}/{image}", self.id)
    }

    /// Asks that `image` ([`Account::image`]) be made ready to start; asked again, it says
    /// whether it is. One the registry does not hold is refused.
    pub fn prepare_image(&self, image: &str) -> Call<Prepared> {
        let short = image.rsplit('/').next().unwrap_or(image).to_owned();
        let inner = required::<Preparation>(Request::new(
            Method::Post,
            self.containers("/image-preparations"),
            Body::Json(json!({ "image": image })),
        ));
        let read = inner.read;
        Call::new(inner.request, move |r| {
            if r.status == 400 {
                return Err(answer(format!(
                    "the account's registry does not hold the container image {short}: push it \
                     with containers/media/push.sh, and set [media] image to the digest it prints"
                )));
            }
            let p = read(r)?;
            match p.status.as_str() {
                "ready" => Ok(Prepared::Ready),
                "pending" => Ok(Prepared::Pending),
                s => Err(answer(format!(
                    "the container image {short} could not be made ready ({s}): {}",
                    p.reason.as_deref().unwrap_or("no reason given")
                ))),
            }
        })
    }

    /// The account's Durable Object namespaces.
    pub fn namespaces(&self) -> List<Namespace> {
        List::pages(
            format!(
                "/accounts/{}/workers/durable_objects/namespaces",
                seg(&self.id)
            ),
            1000,
        )
    }

    /// The container application over a Durable Object namespace; none when there is none.
    pub fn container_application(&self, namespace: &str) -> Call<Option<Application>> {
        optional(Request::new(
            Method::Get,
            self.containers(&format!("/applications/{}", seg(namespace))),
            Body::None,
        ))
    }

    /// Makes the container application whose containers the namespace's objects start.
    pub fn create_container_application(&self, name: &str, namespace: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.containers("/applications"),
            Body::Json(json!({
                "name": name,
                "scheduling_policy": POLICY,
                "durable_objects": {"namespace_id": namespace}
            })),
        ))
    }

    fn containers(&self, rest: &str) -> String {
        format!("/accounts/{}/containers{rest}", seg(&self.id))
    }
}
