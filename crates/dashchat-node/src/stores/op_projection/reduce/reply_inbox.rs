use crate::TopicOperation;
use aliased::Aliasing;

use super::super::{EngineCommand, FollowUp, OpProjection, ProjectionError, Scope};
use crate::stores::{ReplyInboxId, ReplyInboxSide};
use crate::{ContactAcceptOp, DeviceId, SystemNotification};

impl Scope {
    // ACID: TODO: it's not correct to unconditionally save contact info here.
    //             This needs to be limited to only accepted requests.
    pub(super) async fn reduce_reply_inbox(
        &self,
        my_device: DeviceId,
        inbox: ReplyInboxId,
        side: &ReplyInboxSide,
        author: DeviceId,
        operation: &TopicOperation,
        accept: &ContactAcceptOp,
        events: &mut Vec<SystemNotification>,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        OpProjection::enforce_own_agent(author, accept.agent_id)?;
        let peer = accept.peer;
        if matches!(side, ReplyInboxSide::Mine { .. }) {
            self.command(EngineCommand::SaveKeybundle {
                keybundle: accept.keybundle.clone(),
            });
        }
        let requester = if author == my_device { peer } else { my_device };
        if self
            .request_is_answered_on(my_device, peer, requester, (*inbox).into())
            .await?
            && self
                .can_be_direct_chat_with(peer, accept.direct_chat_id)
                .await?
        {
            events.push(self.accept_direct_chat(peer, accept.direct_chat_id).await?);
            self.follow_up(FollowUp::CompleteAcceptedContact { peer });
        } else {
            tracing::warn!(
                op = ?operation.id().aliased(),
                peer = ?peer.aliased(),
                "ignoring an acceptance: it answers no standing request, or names a chat in use"
            );
        }
        Ok(Some(
            self.introduce_agent(author, accept.agent_id, &accept.profile, operation)
                .await?,
        ))
    }
}
