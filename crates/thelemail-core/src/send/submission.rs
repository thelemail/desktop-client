use std::sync::Arc;

use thelemail_mime::{Boundaries, IssuedHeaders, MimeArgs, Party, compose_mime};

use super::error::{Refusal, SendError};
use crate::Core;
use crate::api::submission::{
    RecipientParty, SubmissionIntent, SubmitMessageResponse, upload_intent_message,
};

fn parties(list: &[RecipientParty]) -> Vec<Party> {
    list.iter()
        .map(|p| Party::new(p.name.clone().unwrap_or_default(), &p.address))
        .collect()
}

pub fn intent_message(
    intent: &SubmissionIntent,
    args: &MimeArgs,
    boundaries: &mut dyn Boundaries,
) -> Vec<u8> {
    let addressed = MimeArgs {
        to: parties(&intent.to),
        cc: parties(&intent.cc),
        bcc: Vec::new(),
        ..args.clone()
    };
    let issued = IssuedHeaders {
        date: intent.date.clone(),
        message_id: intent.message_id_header.clone(),
        from_name: intent.from.name.clone().unwrap_or_default(),
        from_address: intent.from.address.clone(),
        in_reply_to: intent.in_reply_to.clone(),
        references: intent.references.clone(),
        reply_to: intent.reply_to.clone(),
    };
    compose_mime(&addressed, &issued, boundaries)
}

pub async fn deliver_cleartext(
    core: &Arc<Core>,
    account_id: &str,
    intent: &SubmissionIntent,
    message: &[u8],
) -> Result<SubmitMessageResponse, SendError> {
    if message.len() as u64 > intent.max_message_bytes {
        return Err(SendError::Rejected {
            refusal: Some(Refusal::TooLarge),
            message: None,
        });
    }
    upload_intent_message(core.api(), account_id, intent, message)
        .await
        .map_err(|e| SendError::from_api(&e))
}
