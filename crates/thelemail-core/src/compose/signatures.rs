use std::sync::Arc;

use crate::Core;
use crate::api::ApiError;
use crate::api::signatures::{self, SignatureRecord};
use crate::compose::signature::{
    OpenedImage, OpenedSignature, open_signature, open_signature_image,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeSignature {
    pub address_id: String,
    pub body_html: String,
    pub enabled: bool,
    pub append_on_reply: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposeSignatures {
    pub list: Vec<ComposeSignature>,
    pub images: Vec<(String, OpenedImage)>,
}

impl ComposeSignatures {
    fn get(&self, address_id: Option<&str>) -> Option<&ComposeSignature> {
        let id = address_id?;
        self.list.iter().find(|s| s.address_id == id)
    }

    pub fn body_for(&self, address_id: Option<&str>) -> &str {
        self.get(address_id).map_or("", |s| s.body_html.as_str())
    }

    pub fn effective_for(&self, address_id: Option<&str>, reply: bool) -> Option<&str> {
        let sig = self.get(address_id)?;
        if sig.body_html.trim().is_empty() || !sig.enabled || (reply && !sig.append_on_reply) {
            return None;
        }
        Some(&sig.body_html)
    }
}

fn opened(
    core: &Arc<Core>,
    account_id: &str,
    records: Vec<SignatureRecord>,
) -> Vec<(ComposeSignature, Vec<String>)> {
    records
        .into_iter()
        .map(|r| {
            let (body_html, keys) = match open_signature(core.keystore(), account_id, &r) {
                OpenedSignature::Doc { doc, .. } => {
                    let keys = doc.images.iter().map(|i| i.object_key.clone()).collect();
                    (doc.body_html, keys)
                }
                OpenedSignature::Locked | OpenedSignature::Unreadable => {
                    (String::new(), Vec::new())
                }
            };
            (
                ComposeSignature {
                    address_id: r.address_id,
                    body_html,
                    enabled: r.enabled,
                    append_on_reply: r.append_on_reply,
                },
                keys,
            )
        })
        .collect()
}

pub async fn load(core: &Arc<Core>, account_id: &str) -> Result<ComposeSignatures, ApiError> {
    let records = signatures::list(core.api(), account_id).await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let opened = tokio::task::spawn_blocking(move || opened(&worker, &account, records))
        .await
        .unwrap_or_default();
    let mut out = ComposeSignatures::default();
    for (sig, keys) in opened {
        for key in keys {
            if out.images.iter().any(|(k, _)| *k == key) {
                continue;
            }
            let Ok(ciphertext) =
                signatures::image_content(core.api(), account_id, &sig.address_id, &key).await
            else {
                continue;
            };
            let worker = core.clone();
            let account = account_id.to_owned();
            let image = tokio::task::spawn_blocking(move || {
                open_signature_image(worker.keystore(), &account, &ciphertext).ok()
            })
            .await
            .ok()
            .flatten();
            if let Some(image) = image {
                out.images.push((key, image));
            }
        }
        out.list.push(sig);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(id: &str, body: &str, enabled: bool, reply: bool) -> ComposeSignature {
        ComposeSignature {
            address_id: id.into(),
            body_html: body.into(),
            enabled,
            append_on_reply: reply,
        }
    }

    #[test]
    fn the_effective_signature_follows_the_web_rules() {
        let all = ComposeSignatures {
            list: vec![
                sig("a1", "<p>Orla</p>", true, false),
                sig("a2", "<p>Off</p>", false, true),
                sig("a3", "  ", true, true),
            ],
            images: Vec::new(),
        };
        assert_eq!(all.effective_for(Some("a1"), false), Some("<p>Orla</p>"));
        assert_eq!(all.effective_for(Some("a1"), true), None);
        assert_eq!(all.effective_for(Some("a2"), false), None);
        assert_eq!(all.effective_for(Some("a3"), false), None);
        assert_eq!(all.effective_for(None, false), None);
        assert_eq!(all.body_for(Some("a2")), "<p>Off</p>");
        assert_eq!(all.body_for(Some("zz")), "");
    }
}
