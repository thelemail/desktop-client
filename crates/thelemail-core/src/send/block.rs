use thelemail_i18n::m;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentStatus {
    Queued,
    Encrypting,
    Uploading,
    Ready,
    Error,
    Cancelled,
}

impl AttachmentStatus {
    fn pending(self) -> bool {
        matches!(self, Self::Queued | Self::Encrypting | Self::Uploading)
    }

    fn failed(self) -> bool {
        matches!(self, Self::Error | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedAttachment {
    pub id: String,
    pub name: String,
    pub status: AttachmentStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendBlock {
    NoSender,
    From { address: String },
    AttachmentFailed { id: String, name: String },
    AttachmentPending { id: String, name: String },
}

pub fn send_block(
    no_sender: bool,
    revoked_from: Option<&str>,
    attachments: &[TrackedAttachment],
) -> Option<SendBlock> {
    if no_sender {
        return Some(SendBlock::NoSender);
    }
    if let Some(address) = revoked_from.filter(|a| !a.is_empty()) {
        return Some(SendBlock::From {
            address: address.to_owned(),
        });
    }
    if let Some(a) = attachments.iter().find(|a| a.status.failed()) {
        return Some(SendBlock::AttachmentFailed {
            id: a.id.clone(),
            name: a.name.clone(),
        });
    }
    attachments
        .iter()
        .find(|a| a.status.pending())
        .map(|a| SendBlock::AttachmentPending {
            id: a.id.clone(),
            name: a.name.clone(),
        })
}

pub fn send_block_text(block: &SendBlock) -> String {
    match block {
        SendBlock::NoSender => m::mail_compose_no_sender().to_owned(),
        SendBlock::From { .. } => m::mail_compose_block_from().to_owned(),
        SendBlock::AttachmentFailed { name, .. } => m::mail_compose_block_att_failed(name),
        SendBlock::AttachmentPending { name, .. } => m::mail_compose_block_att_pending(name),
    }
}

pub fn has_failed_attachment(attachments: &[TrackedAttachment]) -> bool {
    attachments.iter().any(|a| a.status.failed())
}

pub fn attachment_status_text(attachments: &[TrackedAttachment]) -> Option<String> {
    if let Some(a) = attachments.iter().find(|a| a.status.failed()) {
        return Some(m::mail_compose_status_att_failed(&a.name));
    }
    let pending = attachments.iter().filter(|a| a.status.pending()).count() as u64;
    (pending > 0).then(|| m::mail_compose_status_att_pending(pending))
}

pub fn dock_attention(block: Option<&SendBlock>) -> Option<&'static str> {
    match block? {
        SendBlock::From { .. } | SendBlock::NoSender => Some(m::mail_compose_dock_from()),
        SendBlock::AttachmentFailed { .. } => Some(m::mail_compose_dock_att_failed()),
        SendBlock::AttachmentPending { .. } => None,
    }
}
