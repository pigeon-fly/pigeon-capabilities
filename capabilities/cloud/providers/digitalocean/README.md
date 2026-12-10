# pigeon-cloud-digitalocean

DigitalOcean Droplets for the bounded runner health check, as data: the requests for each
step, which requests the token may make, how each answer reads and the prorated cost.

Component `cloud.digitalocean`, layer 2 (Provider), sans-I/O: the create, reconcile, observe and
cleanup calls are request builders and answer readers. A Droplet is the job's only when its id, its
job name and the health-check tag all match; a create with no safe answer is reconciled by name and
never sent again. Job names come from `Env`'s entropy, the cost from `Env`'s time.

Tools (read): `job_name`, `request`, `read`, `allowed`, `estimate`. Write: `droplet_job`
(Create, Spend, Delete), carried out by the host.

## Deferred

- The Spaces settings (`buckets/providers/digitalocean`), the compute pins and the ingest
  runner (`digitalocean_compute.rs`, `digitalocean_ingest.rs`) and the job's records: elsewhere
  or the host's.
