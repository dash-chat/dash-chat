use p2panda::streams::ProcessedOperation;

use super::super::{BadUseOfNode, OpProjection, ProjectionError, operation_timestamp};
use crate::{CodeInboxOp, ContactRequestOp, DeviceId, Payload, SystemNotification, TopicId};

impl OpProjection {
    /// `chat` is the direct chat a preaccept message was written for.
    pub(super) async fn reduce_code_inbox(
        &self,
        my_device: DeviceId,
        chat: TopicId,
        author: DeviceId,
        operation: &ProcessedOperation<Payload>,
        op: &CodeInboxOp,
        node: BadUseOfNode,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        match op {
            CodeInboxOp::ContactRequest(request) => {
                self.reduce_contact_request(my_device, author, operation, request)
                    .await
            }
            CodeInboxOp::Preaccept(op) => {
                self.reduce_chat(chat, author, operation, &op.payload, node)
                    .await
            }
        }
    }

    async fn reduce_contact_request(
        &self,
        my_device: DeviceId,
        author: DeviceId,
        operation: &ProcessedOperation<Payload>,
        request: &ContactRequestOp,
    ) -> Result<Option<SystemNotification>, ProjectionError> {
        let recipient = if author == my_device {
            request.peer
        } else {
            my_device
        };
        self.register_contact_request(my_device, author, recipient)
            .await?;
        self.record_contact_request(
            request.peer,
            author,
            operation_timestamp(operation),
            request.expires_at,
            request.reply_topic.into(),
        )
        .await?;
        Ok(Some(
            self.introduce_agent(author, request.agent_id, &request.profile, operation)
                .await?,
        ))
    }
}
