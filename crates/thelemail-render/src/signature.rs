use crate::dom::{self, DOCUMENT, Dom, NodeId};

pub const SIGNATURE_ATTR: &str = "data-thelemail-signature";
pub const SIGNATURE_IMAGE_ATTR: &str = "data-thelemail-sig-image";

fn body(dom: &Dom) -> Option<NodeId> {
    dom.first_element(DOCUMENT, "body")
}

pub fn unwrap_signature_sentinel(html: &str) -> String {
    if !html.contains(SIGNATURE_ATTR) {
        return html.to_owned();
    }
    let mut dom = dom::parse(html);
    let Some(body) = body(&dom) else {
        return String::new();
    };
    let regions: Vec<NodeId> = dom
        .descendants(body)
        .into_iter()
        .filter(|&id| dom.attr(id, SIGNATURE_ATTR).is_some())
        .collect();
    for region in regions {
        dom.hoist_children(region);
        dom.detach(region);
    }
    dom.inner_html(body)
}

fn wrapped(html: &str) -> Option<(Dom, NodeId)> {
    let dom = dom::parse(&format!("<div>{html}</div>"));
    let body = body(&dom)?;
    let wrapper = dom
        .children(body)
        .find(|&id| dom.element_name(id).is_some())?;
    Some((dom, wrapper))
}

fn signature_images(dom: &Dom, root: NodeId) -> Vec<NodeId> {
    dom.descendants(root)
        .into_iter()
        .filter(|&id| dom.is_html(id, "img") && dom.attr(id, SIGNATURE_IMAGE_ATTR).is_some())
        .collect()
}

pub fn signature_image_keys(html: &str) -> Vec<String> {
    let Some((dom, wrapper)) = wrapped(html) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = Vec::new();
    for img in signature_images(&dom, wrapper) {
        if let Some(key) = dom
            .attr(img, SIGNATURE_IMAGE_ATTR)
            .filter(|k| !k.is_empty())
            && !keys.iter().any(|k| k == key)
        {
            keys.push(key.to_owned());
        }
    }
    keys
}

pub fn place_signature_images(html: &str, cid_for: impl Fn(&str) -> Option<String>) -> String {
    let Some((mut dom, wrapper)) = wrapped(html) else {
        return html.to_owned();
    };
    for img in signature_images(&dom, wrapper) {
        let cid = dom
            .attr(img, SIGNATURE_IMAGE_ATTR)
            .filter(|k| !k.is_empty())
            .and_then(&cid_for);
        match cid {
            Some(cid) => {
                dom.set_attr(img, "src", &format!("cid:{cid}"));
                if let Some(attrs) = dom.attrs_mut(img) {
                    attrs.retain(|a| a.name != SIGNATURE_IMAGE_ATTR);
                }
            }
            None => dom.detach(img),
        }
    }
    dom.inner_html(wrapper)
}

pub fn has_renderable_html(html: &str) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    let dom = dom::parse(html);
    let Some(body) = body(&dom) else {
        return false;
    };
    if !dom.text_content(body).trim().is_empty() {
        return true;
    }
    dom.descendants(body).into_iter().any(|id| {
        ["img", "table", "hr", "video", "audio"]
            .iter()
            .any(|tag| dom.is_html(id, tag))
    })
}

fn unhosted_images(dom: &Dom, root: NodeId) -> Vec<NodeId> {
    dom.descendants(root)
        .into_iter()
        .filter(|&id| dom.is_html(id, "img") && dom.attr(id, SIGNATURE_IMAGE_ATTR).is_none())
        .collect()
}

pub fn unhosted_image_sources(html: &str) -> Vec<String> {
    let Some((dom, wrapper)) = wrapped(html) else {
        return Vec::new();
    };
    unhosted_images(&dom, wrapper)
        .into_iter()
        .map(|img| dom.attr(img, "src").unwrap_or("").to_owned())
        .collect()
}

pub fn host_signature_images(html: &str, key_for: impl Fn(&str) -> Option<String>) -> String {
    let Some((mut dom, wrapper)) = wrapped(html) else {
        return html.to_owned();
    };
    let pending = unhosted_images(&dom, wrapper);
    if pending.is_empty() {
        return html.to_owned();
    }
    for img in pending {
        let src = dom.attr(img, "src").unwrap_or("").to_owned();
        match key_for(&src) {
            Some(key) => {
                dom.set_attr(img, SIGNATURE_IMAGE_ATTR, &key);
                dom.set_attr(img, "src", "");
                if let Some(attrs) = dom.attrs_mut(img) {
                    attrs.retain(|a| a.name != "srcset");
                }
            }
            None => dom.detach(img),
        }
    }
    dom.inner_html(wrapper)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Related {
        #[serde(rename = "contentId")]
        content_id: String,
    }

    #[derive(Deserialize)]
    struct Case {
        input: String,
        unwrapped: String,
        #[serde(rename = "bodyHtml")]
        body_html: Option<String>,
        related: Vec<Related>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        images: HashMap<String, serde_json::Value>,
        cases: Vec<Case>,
    }

    #[test]
    fn packs_signature_images_like_the_web_client() {
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/render/signature-pack.json"
        ))
        .expect("fixture");
        let fixture: Fixture = serde_json::from_str(&raw).expect("parse");
        assert!(fixture.cases.len() >= 10);
        for case in fixture.cases {
            assert_eq!(
                unwrap_signature_sentinel(&case.input),
                case.unwrapped,
                "{}",
                case.input
            );
            if case.input.is_empty() {
                assert_eq!(case.body_html.as_deref(), Some(""));
                continue;
            }
            let stripped = unwrap_signature_sentinel(&case.input);
            let mut cids: Vec<(String, String)> = Vec::new();
            for key in signature_image_keys(&stripped) {
                if fixture.images.contains_key(&key) {
                    cids.push((key, case.related[cids.len()].content_id.clone()));
                }
            }
            assert_eq!(cids.len(), case.related.len(), "{}", case.input);
            let packed = place_signature_images(&stripped, |key| {
                cids.iter().find(|(k, _)| k == key).map(|(_, c)| c.clone())
            });
            assert_eq!(Some(packed), case.body_html, "{}", case.input);
        }
    }

    #[test]
    fn renderable_html_matches_the_web_rule() {
        assert!(!has_renderable_html(""));
        assert!(!has_renderable_html("<p></p>"));
        assert!(!has_renderable_html("<p> <br> </p>"));
        assert!(has_renderable_html("<p>Ada</p>"));
        assert!(has_renderable_html(
            "<p><img data-thelemail-sig-image=\"k\" src=\"\"></p>"
        ));
        assert!(has_renderable_html("<hr>"));
    }

    #[test]
    fn unhosted_images_are_hosted_or_dropped() {
        let html = "<p>Ada <img src=\"data:image/png;base64,AA\" srcset=\"x 2x\" alt=\"a\"><img data-thelemail-sig-image=\"done\" src=\"\"><img src=\"https://x.test/i.png\"></p>";
        assert_eq!(
            unhosted_image_sources(html),
            vec![
                "data:image/png;base64,AA".to_owned(),
                "https://x.test/i.png".to_owned()
            ]
        );
        let out = host_signature_images(html, |src| {
            src.starts_with("data:").then(|| "k1".to_owned())
        });
        assert_eq!(
            out,
            "<p>Ada <img src=\"\" alt=\"a\" data-thelemail-sig-image=\"k1\"><img data-thelemail-sig-image=\"done\" src=\"\"></p>"
        );
    }
}
