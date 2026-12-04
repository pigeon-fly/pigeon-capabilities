//! The files around the pages: Atom and RSS feeds, the sitemap and `robots.txt`. Each is given
//! only public entries and pages; nothing here reads a private one.

use pigeon_web::html::esc_xml;
use pigeon_web::{Entry, SiteConfig};

/// When the feed last changed: its newest entry's change, else the epoch (a build has no clock).
fn updated(entries: &[Entry]) -> String {
    entries
        .iter()
        .filter_map(Entry::changed)
        .max_by_key(|d| d.instant())
        .map_or_else(|| "1970-01-01T00:00:00Z".into(), pigeon_web::Date::iso)
}

/// An Atom feed of `entries` (public, newest first), served at `path`.
pub fn atom(config: &SiteConfig, title: &str, base: &str, path: &str, entries: &[Entry]) -> String {
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    o.push_str(&format!(
        "<feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"{}\">\n",
        esc_xml(&config.language)
    ));
    o.push_str(&format!("<title>{}</title>\n", esc_xml(title)));
    if !config.description.is_empty() {
        o.push_str(&format!(
            "<subtitle>{}</subtitle>\n",
            esc_xml(&config.description)
        ));
    }
    o.push_str(&format!(
        "<link rel=\"self\" type=\"application/atom+xml\" href=\"{}\"/>\n",
        esc_xml(&format!("{base}{path}"))
    ));
    o.push_str(&format!(
        "<link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>\n",
        esc_xml(&format!("{base}/"))
    ));
    o.push_str(&format!("<updated>{}</updated>\n", updated(entries)));
    o.push_str(&format!("<id>{}</id>\n", esc_xml(&format!("{base}{path}"))));
    for e in entries {
        let url = format!("{base}{}", e.path);
        o.push_str("<entry>\n");
        o.push_str(&format!("<title>{}</title>\n", esc_xml(&e.title)));
        if let Some(d) = &e.date {
            o.push_str(&format!("<published>{}</published>\n", d.iso()));
        }
        if let Some(d) = e.changed() {
            o.push_str(&format!("<updated>{}</updated>\n", d.iso()));
        }
        o.push_str(&format!(
            "<link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>\n",
            esc_xml(&url)
        ));
        o.push_str(&format!("<id>{}</id>\n", esc_xml(&url)));
        for t in &e.tags {
            o.push_str(&format!("<category term=\"{}\"/>\n", esc_xml(t)));
        }
        o.push_str(&format!("<summary>{}</summary>\n", esc_xml(&e.summary)));
        o.push_str(&format!(
            "<content type=\"html\">{}</content>\n",
            esc_xml(&e.html)
        ));
        o.push_str("</entry>\n");
    }
    o.push_str("</feed>\n");
    o
}

/// An RSS 2.0 feed of `entries` (public, newest first), served at `path`.
pub fn rss(config: &SiteConfig, title: &str, base: &str, path: &str, entries: &[Entry]) -> String {
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    o.push_str("<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n<channel>\n");
    o.push_str(&format!("<title>{}</title>\n", esc_xml(title)));
    o.push_str(&format!("<link>{}</link>\n", esc_xml(&format!("{base}/"))));
    o.push_str(&format!(
        "<description>{}</description>\n",
        esc_xml(&config.description)
    ));
    o.push_str(&format!(
        "<language>{}</language>\n",
        esc_xml(&config.language)
    ));
    o.push_str(&format!(
        "<atom:link href=\"{}\" rel=\"self\" type=\"application/rss+xml\"/>\n",
        esc_xml(&format!("{base}{path}"))
    ));
    for e in entries {
        let url = format!("{base}{}", e.path);
        o.push_str("<item>\n");
        o.push_str(&format!("<title>{}</title>\n", esc_xml(&e.title)));
        o.push_str(&format!("<link>{}</link>\n", esc_xml(&url)));
        o.push_str(&format!(
            "<guid isPermaLink=\"true\">{}</guid>\n",
            esc_xml(&url)
        ));
        if let Some(d) = &e.date {
            o.push_str(&format!("<pubDate>{}</pubDate>\n", d.rfc822()));
        }
        for t in &e.tags {
            o.push_str(&format!("<category>{}</category>\n", esc_xml(t)));
        }
        o.push_str(&format!(
            "<description>{}</description>\n",
            esc_xml(&e.summary)
        ));
        o.push_str("</item>\n");
    }
    o.push_str("</channel>\n</rss>\n");
    o
}

/// The sitemap: each public page's URL, with its entry's last change when it is one.
pub fn sitemap(urls: &[(String, Option<String>)]) -> String {
    let mut o = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    let mut urls = urls.to_vec();
    urls.sort();
    for (loc, lastmod) in urls {
        o.push_str(&format!("<url><loc>{}</loc>", esc_xml(&loc)));
        if let Some(l) = lastmod {
            o.push_str(&format!("<lastmod>{}</lastmod>", esc_xml(&l)));
        }
        o.push_str("</url>\n");
    }
    o.push_str("</urlset>\n");
    o
}

/// `robots.txt`: everything may be crawled, and the sitemap is named. Private paths are never
/// listed here: a `Disallow` line would name them to anyone.
pub fn robots(base: &str) -> String {
    format!("User-agent: *\nAllow: /\n\nSitemap: {base}/sitemap.xml\n")
}
