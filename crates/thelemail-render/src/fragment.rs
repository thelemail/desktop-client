use html5ever::ns;

use crate::dom::{self, DOCUMENT, Data, Dom, NodeId};
use crate::sanitize::{SanitizeOptions, sanitize_html};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fragment {
    pub nodes: Vec<FragmentNode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FragmentNode {
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<FragmentNode>,
    },
    Text(String),
}

impl FragmentNode {
    pub fn attr(&self, name: &str) -> Option<&str> {
        match self {
            Self::Element { attrs, .. } => attrs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str()),
            Self::Text(_) => None,
        }
    }
}

pub fn sanitize_fragment(raw: &str, options: &SanitizeOptions<'_>) -> Fragment {
    let clean = sanitize_html(raw, options);
    if clean.is_empty() {
        return Fragment::default();
    }
    let mut dom = dom::parse(&format!("<remove></remove>{clean}"));
    let Some(body) = dom.first_element(DOCUMENT, "body") else {
        return Fragment::default();
    };
    if let Some(first) = dom.first_child(body) {
        dom.detach(first);
    }
    Fragment {
        nodes: children(&dom, body),
    }
}

fn children(dom: &Dom, parent: NodeId) -> Vec<FragmentNode> {
    dom.children(parent)
        .filter_map(|id| node(dom, id))
        .collect()
}

fn node(dom: &Dom, id: NodeId) -> Option<FragmentNode> {
    match &dom.nodes[id].data {
        Data::Text(text) => Some(FragmentNode::Text(text.clone())),
        Data::Element { name, attrs, .. } => {
            if name.ns != ns!(html) {
                let children = children(dom, id);
                return Some(FragmentNode::Element {
                    tag: String::new(),
                    attrs: Vec::new(),
                    children,
                });
            }
            let tag = name.local.to_ascii_lowercase().to_string();
            if tag == "style" {
                return None;
            }
            Some(FragmentNode::Element {
                tag,
                attrs: attrs
                    .iter()
                    .map(|attr| (attr.name.to_ascii_lowercase(), attr.value.clone()))
                    .collect(),
                children: children(dom, id),
            })
        }
        Data::Comment(_) | Data::Document | Data::Doctype | Data::Fragment => None,
    }
}

#[cfg(test)]
mod tests {
    use thelemail_mime::InlineParts;

    use super::*;

    fn fragment(html: &str) -> Fragment {
        let parts = InlineParts::new();
        sanitize_fragment(
            html,
            &SanitizeOptions {
                inline: &parts,
                strip_tracking: true,
            },
        )
    }

    fn tags(nodes: &[FragmentNode], out: &mut Vec<String>) {
        for node in nodes {
            if let FragmentNode::Element { tag, children, .. } = node {
                out.push(tag.clone());
                tags(children, out);
            }
        }
    }

    #[test]
    fn keeps_structure_of_clean_markup() {
        let out = fragment("<p>a <b>b</b><br>c</p><ul><li>x</li></ul>");
        let mut names = Vec::new();
        tags(&out.nodes, &mut names);
        assert_eq!(names, ["p", "b", "br", "ul", "li"]);
    }

    #[test]
    fn plain_text_is_one_text_node() {
        assert_eq!(
            fragment("just text").nodes,
            [FragmentNode::Text("just text".into())]
        );
    }

    #[test]
    fn scripts_handlers_and_hostile_links_never_survive() {
        let out = fragment(
            "<p onclick=\"x()\">a<script>alert(1)</script><a href=\"javascript:alert(1)\">l</a>\
             <iframe src=\"https://e.test\"></iframe><style>p{}</style></p>",
        );
        let mut names = Vec::new();
        tags(&out.nodes, &mut names);
        assert!(
            !names
                .iter()
                .any(|t| t == "script" || t == "iframe" || t == "style")
        );
        fn walk(nodes: &[FragmentNode]) {
            for node in nodes {
                if let FragmentNode::Element {
                    attrs, children, ..
                } = node
                {
                    for (key, value) in attrs {
                        assert!(!key.starts_with("on"), "{key}");
                        assert!(
                            !value.to_ascii_lowercase().contains("javascript:"),
                            "{value}"
                        );
                    }
                    walk(children);
                }
            }
        }
        walk(&out.nodes);
    }

    #[test]
    fn hostile_vectors_produce_no_active_content() {
        #[derive(serde::Deserialize)]
        struct Vector {
            name: String,
            html: String,
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/render/hostile.json"
        );
        let vectors: Vec<Vector> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for vector in vectors {
            let mut names = Vec::new();
            tags(&fragment(&vector.html).nodes, &mut names);
            for banned in [
                "script", "iframe", "object", "embed", "form", "base", "meta",
            ] {
                assert!(
                    !names.iter().any(|t| t == banned),
                    "{}: {banned}",
                    vector.name
                );
            }
        }
    }
}
