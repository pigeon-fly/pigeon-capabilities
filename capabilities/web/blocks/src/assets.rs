//! The blocks' stylesheet and their one script, served by the site as they are. Only
//! `timeline`'s switches have a script; with `scripts = false` it is not linked and the
//! timeline renders its static form. The hero's typing is CSS (`typing`).

use pigeon_web::File;

/// Every block's styles.
pub const CSS: &str = include_str!("../assets/blocks.css");
/// The timeline's switches.
pub const TIMELINE_JS: &str = include_str!("../assets/timeline.js");

/// Where the site serves them.
pub const CSS_PATH: &str = "/assets/blocks.css";
pub const TIMELINE_JS_PATH: &str = "/assets/timeline.js";

/// The files: site path, body, content type.
pub const FILES: [(&str, &str, &str); 2] = [
    (CSS_PATH, CSS, File::CSS),
    (TIMELINE_JS_PATH, TIMELINE_JS, File::JS),
];
