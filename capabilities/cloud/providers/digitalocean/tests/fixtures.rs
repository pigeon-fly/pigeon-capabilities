//! The tool fixtures.

use pigeon_cloud_digitalocean::DigitalOcean;

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(DigitalOcean, "fixtures/tools");
}

#[test]
fn every_request_the_job_makes_is_allowed() {
    use pigeon_cloud_digitalocean::droplet;
    let name = droplet::job_name(&[7; 32]);
    let requests = [
        droplet::create(&name, "").unwrap_or_else(|p| panic!("{p}")),
        droplet::lookup(&name).unwrap_or_else(|p| panic!("{p}")),
        droplet::observe(&name, 9).unwrap_or_else(|p| panic!("{p}")),
        droplet::delete(&name, 9).unwrap_or_else(|p| panic!("{p}")),
    ];
    for r in requests {
        assert!(droplet::allowed(r.method, &r.url), "{r:?}");
    }
}
