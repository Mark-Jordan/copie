//! The phone client, embedded so a gateway is one binary with no install step.
//!
//! These are compiled into the UI cdylib. Serving them from memory keeps the
//! package layout unchanged and means a stale file on disk can never be served
//! to a device that the running gateway did not ship with.

pub const INDEX: &str = include_str!("../assets/index.html");
pub const APP_JS: &str = include_str!("../assets/app.js");
pub const APP_CSS: &str = include_str!("../assets/app.css");

pub const MANIFEST: &str = r##"{
  "name": "copie",
  "short_name": "copie",
  "start_url": "/",
  "scope": "/",
  "display": "standalone",
  "background_color": "#0d0e10",
  "theme_color": "#111214",
  "icons": [{ "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any" }]
}
"##;

pub const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <rect width="32" height="32" rx="7" fill="#111214"/>
  <g fill="#6aa6ff">
    <rect x="6" y="6" width="8" height="8" rx="2"/>
    <rect x="18" y="6" width="8" height="8" rx="2"/>
    <rect x="6" y="18" width="8" height="8" rx="2"/>
    <rect x="18" y="18" width="8" height="8" rx="2" opacity="0.35"/>
  </g>
</svg>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_speaks_the_harness_protocol() {
        // The page must talk to the same frame API the desktop bridge uses.
        for request in ["hello", "attach_session", "get_history", "send_message"] {
            assert!(APP_JS.contains(request), "app.js must send {request}");
        }
        assert!(APP_JS.contains("peer_user_message"));
        assert!(APP_JS.contains("/api/files"));
    }

    #[test]
    fn the_page_carries_mobile_viewport_and_assets() {
        assert!(INDEX.contains("viewport-fit=cover"));
        assert!(INDEX.contains("/app.js"));
        assert!(INDEX.contains("/app.css"));
        assert!(APP_CSS.contains("safe-area-inset-bottom"));
        // iOS zooms a page when a focused field is under 16px.
        assert!(APP_CSS.contains("font-size: 16px"));
    }

    #[test]
    fn every_element_the_client_touches_is_cached() {
        // cacheElements turns hyphenated ids into camelCase keys; a mismatch
        // leaves els.<name> undefined and kills every handler bound after it.
        let start = APP_JS.find("function cacheElements").expect("cacheElements");
        let end = APP_JS[start..].find("].forEach").expect("forEach") + start;
        let block = &APP_JS[start..end];
        let mut cached = std::collections::HashSet::new();
        let mut rest = block;
        while let Some(open) = rest.find('\'') {
            let after = &rest[open + 1..];
            let close = after.find('\'').expect("closing quote");
            let id = &after[..close];
            let mut key = String::new();
            let mut upper = false;
            for ch in id.chars() {
                if ch == '-' {
                    upper = true;
                } else if upper {
                    key.extend(ch.to_uppercase());
                    upper = false;
                } else {
                    key.push(ch);
                }
            }
            cached.insert(key);
            rest = &after[close + 1..];
        }
        assert!(cached.contains("pairForm"), "cacheElements parsed {cached:?}");
        let mut rest = APP_JS;
        while let Some(pos) = rest.find("els.") {
            let tail = &rest[pos + 4..];
            let len = tail
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .map(char::len_utf8)
                .sum::<usize>();
            if len > 0 {
                let name = &tail[..len];
                assert!(cached.contains(name), "els.{name} is not cached by cacheElements");
            }
            rest = &tail[len..];
        }
    }

    #[test]
    fn the_manifest_is_valid_json() {
        let value: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(value["display"], "standalone");
        assert_eq!(value["start_url"], "/");
    }

    #[test]
    fn the_icon_is_an_svg_document() {
        assert!(ICON_SVG.contains("<svg"));
        assert!(ICON_SVG.contains("viewBox"));
    }
}
