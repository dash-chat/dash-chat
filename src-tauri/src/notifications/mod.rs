mod notification_avatar;
mod notified_operations_store;

#[cfg(any(mobile, test))]
pub mod push_notifications;

pub(crate) use notified_operations_store::NotifiedOperationsStore;

use anyhow::Context;
use dashchat_node::{
    AgentId, ChatId, DeviceId, MediaBundle, MediaMetadata, Node, Payload, TopicId,
};
use p2panda::operation::Header;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{NotificationData, NotificationExt, PermissionState};

use crate::node::AppNodeManager;
use crate::node::FrontendTopic;

/// Run a notification plugin call on the blocking pool. On mobile each call
/// parks its thread until the native side answers, which can take seconds
/// (FCM's getToken, or `show()` asking the webview for its route); on a
/// runtime worker that stalls unrelated commands, e.g. creating a contact code.
pub(crate) async fn run_plugin_call<T: Send + 'static>(
    call: impl FnOnce() -> T + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(call)
        .await
        .context("notification plugin call panicked")
}

/// Returns `true` iff the user has both enabled notifications in app settings
/// and granted OS-level permission. On desktop the permission state is always
/// `Granted` so this collapses to the settings check.
pub(crate) async fn are_notifications_enabled(handle: &AppHandle) -> bool {
    if !crate::settings::load_settings(handle).notifications_enabled {
        return false;
    }
    let h = handle.clone();
    matches!(
        run_plugin_call(move || h.notification().permission_state()).await,
        Ok(Ok(PermissionState::Granted))
    )
}

/// Show a system notification for an operation that arrived through the
/// sync pipeline (local mailbox server, p2p sync). Mirrors the push-path
/// behavior: same `NotificationData` shape, stable op-hash id,
/// foreground-suppression handled by the plugin.
pub(crate) async fn show_sync_notification(
    app_handle: &AppHandle,
    notification: &dashchat_node::OpNotification,
) {
    if !are_notifications_enabled(app_handle).await {
        return;
    }

    let Some(app_node_manager) = app_handle.try_state::<AppNodeManager>() else {
        return;
    };

    let Ok(node) = app_node_manager.get().await else {
        return;
    };
    let Some(data) = unannounced_notification(
        &node,
        &app_node_manager.notified_operations_store(),
        notification,
    )
    .await
    else {
        return;
    };
    let h = app_handle.clone();
    match run_plugin_call(move || show_notification_from_data(&h, data)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) | Err(err) => log::error!("Failed to show sync-path notification: {err:?}"),
    }
}

/// The notification for an operation that arrived through sync, recorded as
/// announced; `None` when it has none, or was announced already.
pub(crate) async fn unannounced_notification(
    node: &Node,
    notified_operations_store: &NotifiedOperationsStore,
    notification: &dashchat_node::OpNotification,
) -> Option<NotificationData> {
    let data = build_notification_data(
        node,
        notification.topic,
        &notification.header,
        notification.payload.as_ref(),
    )
    .await?;
    match notified_operations_store
        .record_notified_operation(notification.header.hash())
        .await
    {
        Ok(false) => {
            log::debug!("Skipping sync notification: op already notified");
            return None;
        }
        Ok(true) => {}
        Err(err) => {
            log::error!("Failed to record notified operation: {err:?} — proceeding anyway");
        }
    }
    log::info!(
        "Notifying about a synced operation {}",
        notification.header.hash()
    );
    Some(data)
}

fn show_notification_from_data(handle: &AppHandle, data: NotificationData) -> anyhow::Result<()> {
    let mut builder = handle.notification().builder().id(data.id);
    if let Some(title) = data.title {
        builder = builder.title(title);
    }
    if let Some(body) = data.body {
        builder = builder.body(body);
    }
    if let Some(icon) = data.icon {
        builder = builder.icon(icon);
    }
    if let Some(bytes) = data.large_icon_bytes {
        builder = builder.large_icon_bytes(bytes);
    }
    if let Some(letter_tile) = data.large_icon_letter_tile {
        builder = builder.large_icon_letter_tile(letter_tile);
    }
    if let Some(group) = data.group {
        builder = builder.group(group);
    }
    if let Some(route) = data.route {
        builder = builder.route(route);
    }
    builder = builder.sound(data.sound.unwrap_or_else(|| "default".to_string()));
    if let Some(style) = data.conversation_style {
        builder = builder.conversation_style(style);
    }
    builder.show()?;
    Ok(())
}

/// Build the system notification for a freshly-processed p2panda operation.
///
/// Shared between the FCM/APNs entry point (`receive_push_notification`) and the
/// foreground sync loop (`notification_loop` in `app_node_manager.rs`). Returns `None`
/// when the op should not produce a user-facing notification (own message, payload
/// variant we don't surface, etc.).
pub async fn build_notification_data(
    node: &Node,
    topic: TopicId,
    header: &Header,
    payload: Option<&Payload>,
) -> Option<NotificationData> {
    let sender_device_id = DeviceId::from(header.verifying_key);
    if sender_device_id == node.device_id() {
        return None;
    }

    // A blocked contact's operations are thrown away as they arrive
    match node.projection.is_author_blocked(&sender_device_id).await {
        Ok(false) => {}
        Ok(true) => return None,
        Err(err) => {
            log::error!("Failed to check whether {sender_device_id:?} is blocked: {err:?}");
            return None;
        }
    }

    let id = match stable_notification_id(header.hash().as_bytes()) {
        Ok(id) => id,
        Err(err) => {
            log::error!("Failed to derive stable notification id: {err:?}");
            return None;
        }
    };

    let Some(payload) = payload else {
        #[cfg(any(mobile, test))]
        {
            return auth_control_op_notification(node, header, topic, sender_device_id, id).await;
        }
        #[cfg(not(any(mobile, test)))]
        {
            let _ = (header, sender_device_id, id);
            return None;
        }
    };

    match payload {
        Payload::Chat(dashchat_node::ChatPayload::Message(content)) => {
            if is_copy_of_held_operation(node, topic, header).await {
                return None;
            }
            chat_message_notification(node, topic, sender_device_id, content, id).await
        }
        Payload::Inbox(sealed) => {
            let Ok(dashchat_node::InboxPlaintext::ContactRequest { profile, .. }) =
                node.open_sealed_payload(topic, sender_device_id, sealed)
            else {
                return None;
            };
            // Entering someone's link publishes into the inbox their QR code
            // advertises, which subscribes us to it — so the requests other
            // people send them arrive on our device too. Only the inbox's
            // owner announces what is in it.
            match node.my_inbox_topics().await {
                Ok(mine) if mine.contains(&topic) => {}
                Ok(_) => return None,
                Err(err) => {
                    log::error!("Failed to load our inbox topics: {err:?}");
                    return None;
                }
            }
            // Someone we already scanned, adding us back, is completing the
            // exchange we started rather than asking for one: announcing it as
            // a new request tells the user a stranger wrote to them. Matched on
            // the device, since an exchange we started knows no agent id until
            // their ack arrives.
            match node.has_outgoing_pending_request(sender_device_id).await {
                Ok(true) => return None,
                Ok(false) => {}
                Err(err) => {
                    log::error!("Failed to load our outgoing contact requests: {err:?}");
                    return None;
                }
            }
            // A contact whose request expired before our acceptance reached
            // them sends another: the chat shows no request for it.
            match node.is_accepted_contact(sender_device_id).await {
                Ok(true) => return None,
                Ok(false) => {}
                Err(err) => {
                    log::error!(
                        "Failed to check whether {sender_device_id:?} is a contact: {err:?}"
                    );
                    return None;
                }
            }
            let chat_topic = match node.direct_chat_id(sender_device_id).await {
                Ok(Some(chat_topic)) => chat_topic,
                Ok(None) => return None,
                Err(err) => {
                    log::error!("Failed to look up the direct chat of a contact request: {err:?}");
                    return None;
                }
            };
            Some(NotificationData {
                id,
                title: Some(sonix_i18n::t!("newContactRequest")),
                body: Some(profile.name.clone()),
                icon: Some("ic_stat_icon".to_string()),
                group: Some(topic.to_hex()),
                route: Some(format!(
                    "/direct-chats/{}",
                    frontend_topic(node, chat_topic.into()).await
                )),
                ..Default::default()
            })
        }
        _ => None,
    }
}

/// Whether the operation `header` heads is a copy of one the chat `topic`
/// already holds. The messages a contact request carried are published again
/// into the chat's space once it is accepted, each copy under a hash of its
/// own, and the recipient has had the original in front of them.
async fn is_copy_of_held_operation(node: &Node, topic: TopicId, header: &Header) -> bool {
    let hash = header.hash();
    let held = async {
        let Some(reference) = node.recorded_op_reference(topic, hash).await? else {
            return Ok(false);
        };
        let copies = node
            .projection
            .resolve_op_reference(topic, &reference)
            .await?;
        anyhow::Ok(copies.iter().any(|copy| *copy != hash))
    };
    match held.await {
        Ok(held) => held,
        Err(err) => {
            log::error!("Failed to look up the copies of {hash}: {err:?}");
            false
        }
    }
}

async fn chat_message_notification(
    node: &Node,
    topic: TopicId,
    sender_device_id: DeviceId,
    content: &dashchat_node::ChatMessageContent,
    id: i32,
) -> Option<NotificationData> {
    let sender_agent_id = match node.lookup_contact(sender_device_id).await {
        Ok(agent_id) => agent_id,
        Err(err) => {
            log::error!("Failed to lookup contact for sender {sender_device_id:?}: {err:?}");
            None
        }
    };

    let is_direct_chat = is_direct_chat_with(node, topic, sender_device_id).await;
    let mut qr_code_name = None;
    if is_direct_chat {
        let accepted = match sender_agent_id {
            Some(agent_id) => is_accepted_agent(node, agent_id).await,
            None => false,
        };
        if !accepted {
            // Someone whose code we scanned writes to a chat that already shows
            // their messages, while their acceptance may still be on its way:
            // without a mailbox it only arrives once both devices meet again.
            let request = match node.outgoing_contact_request(sender_device_id).await {
                Ok(Some(request)) => request,
                Ok(None) => return None,
                Err(err) => {
                    log::error!("Failed to load our outgoing contact request: {err:?}");
                    return None;
                }
            };
            qr_code_name = Some(request.profile_name).filter(|name| !name.is_empty());
        }
    } else if !is_member_of(node, topic).await {
        return None;
    }

    let sender_profile = if let Some(agent_id) = sender_agent_id {
        node.projection.get_profile(agent_id).await.ok().flatten()
    } else {
        None
    };

    let sender_name = sender_profile
        .as_ref()
        .map(|p| p.name.clone())
        .filter(|name| !name.is_empty())
        .or(qr_code_name);
    let (sender_avatar, sender_letter_tile) =
        notification_avatar::notification_avatar(sender_profile);

    let frontend_topic = frontend_topic(node, topic).await;
    let chat_route = if is_direct_chat {
        format!("/direct-chats/{}", frontend_topic)
    } else {
        format!("/group-chat/{}", frontend_topic)
    };

    let message_text: &str = content.message();
    let body_text = if message_text.is_empty() {
        match content.media() {
            Some(media) => media_placeholder(media),
            None => String::new(),
        }
    } else {
        match message_text.char_indices().nth(200) {
            Some((idx, _)) => format!("{}...", &message_text[..idx]),
            None => message_text.to_string(),
        }
    };

    #[cfg(mobile)]
    let sender_id = conversation_sender_id(sender_agent_id, sender_name.is_some());

    let data = NotificationData {
        id,
        title: Some(sender_name.unwrap_or_else(|| sonix_i18n::t!("newMessage"))),
        body: Some(body_text),
        icon: Some("ic_stat_icon".to_string()),
        large_icon_bytes: sender_avatar,
        large_icon_letter_tile: sender_letter_tile,
        group: Some(frontend_topic.to_string()),
        route: Some(chat_route),
        ..Default::default()
    };

    #[cfg(mobile)]
    let data =
        in_conversation_thread(node, topic, frontend_topic, is_direct_chat, sender_id, data).await;

    Some(data)
}

/// The key that keeps each sender of a conversation thread one person, so
/// different senders in a group don't collapse into one.
#[cfg(mobile)]
fn conversation_sender_id(
    sender_agent_id: Option<AgentId>,
    sender_has_name: bool,
) -> Option<String> {
    // iOS would learn a sender with no name as a contact called "New message".
    sender_agent_id
        .filter(|_| sender_has_name || cfg!(target_os = "android"))
        .map(|agent_id| agent_id.to_hex())
}

/// `data` as an entry of `topic`'s conversation thread: an Android
/// MessagingStyle thread, an iOS Communication Notification. A group's thread
/// carries its name, size and avatar. The thread is told apart by `named`,
/// which a direct chat keeps when its contact request is accepted.
#[cfg(mobile)]
async fn in_conversation_thread(
    node: &Node,
    topic: TopicId,
    named: FrontendTopic,
    is_direct_chat: bool,
    sender_id: Option<String>,
    data: NotificationData,
) -> NotificationData {
    let (conversation_title, recipient_count, conversation_icon_bytes) = if is_direct_chat {
        (None, None, None)
    } else {
        (
            Some(group_title(node, topic).await),
            group_recipient_count(node, topic).await,
            Some(group_avatar(node, topic).await),
        )
    };
    let data = NotificationData {
        conversation_style: Some(tauri_plugin_notification::ConversationStyle {
            sender_id,
            conversation_title,
            recipient_count,
            conversation_icon_bytes,
        }),
        ..data
    };

    // Android appends to the thread already showing at the same id, so a
    // conversation needs one id for all its notifications.
    //
    // TODO: XOR the truncated topic id with a node-specific secret before
    // using it as the notification id. The first 4 bytes are
    // public-derivable, so an adversary could mine a contact whose topic
    // id shares a 4-byte LE prefix with an existing conversation and get
    // their messages collapsed into the wrong MessagingStyle thread.
    if !cfg!(target_os = "android") {
        return data;
    }
    NotificationData {
        id: stable_notification_id(named.as_bytes()).unwrap_or_else(|err| {
            log::error!("Failed to derive Android MessagingStyle id from topic: {err:?}");
            data.id
        }),
        group: Some("dashchat.chats".to_string()),
        ..data
    }
}

/// How the frontend names the chat at `topic`. A notification's route and
/// thread are made from it, so they stay the same for a direct chat once its
/// contact request is accepted.
async fn frontend_topic(node: &Node, topic: TopicId) -> FrontendTopic {
    match FrontendTopic::of(node, topic).await {
        Ok(named) => named,
        Err(err) => {
            log::error!("Failed to look up how the frontend names {topic}: {err:?}");
            topic.into()
        }
    }
}

async fn is_direct_chat_with(node: &Node, topic: TopicId, peer: DeviceId) -> bool {
    match node
        .projection
        .direct_chat_peer(ChatId::from_topic_id(topic))
        .await
    {
        Ok(known_peer) => known_peer == Some(peer),
        Err(err) => {
            log::error!("Failed to look up whether {topic} is a direct chat: {err:?}");
            false
        }
    }
}

/// Whether `agent_id` is a contact we accepted. Unlike `Node::is_accepted_contact`
/// this takes the agent id the caller already resolved for the sender's device.
async fn is_accepted_agent(node: &Node, agent_id: AgentId) -> bool {
    match node.accepted_contact_agent_ids().await {
        Ok(accepted) => accepted.contains(&agent_id),
        // Fails open: the chat shows the message whatever this lookup says, so
        // the caller goes on to check whether we scanned the sender's code.
        Err(err) => {
            log::error!("Failed to load accepted contacts: {err:?}");
            false
        }
    }
}

/// Whether we are still in the group `topic` names. Leaving one does not stop
/// its messages arriving — the node keeps syncing the group and rejects what
/// comes after the departure — so what is not shown in the chat must not be
/// announced either.
async fn is_member_of(node: &Node, topic: TopicId) -> bool {
    match space_membership(node, topic).await {
        Ok(membership) => membership == Some(true),
        Err(err) => {
            log::error!("Failed to load the members of {topic}: {err:?}");
            false
        }
    }
}

/// Whether we are among the members of `topic`'s space, or `None` when we hold
/// no group for it: an inbox topic, or a space we have not joined yet.
async fn space_membership(node: &Node, topic: TopicId) -> anyhow::Result<Option<bool>> {
    let members = node.space_members(topic).await?;
    if members.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        members
            .iter()
            .any(|(member, _)| *member == node.device_id()),
    ))
}

/// Signal-style placeholder body for a media message with no caption,
/// e.g. "📷 Photo", "📎 report.pdf", "🎤 Voice message".
fn media_placeholder(media: &MediaBundle) -> String {
    if let Some(MediaMetadata::File { name, .. }) = media
        .iter()
        .find(|item| matches!(item, MediaMetadata::File { .. }))
    {
        return format!("📎 {name}");
    }
    if media
        .iter()
        .any(|item| matches!(item, MediaMetadata::VoiceNote { .. }))
    {
        return format!("🎤 {}", sonix_i18n::t!("voiceMessage"));
    }
    let photos = media
        .iter()
        .filter(|item| matches!(item, MediaMetadata::Photo { .. }))
        .count();
    match photos {
        0 => String::new(),
        1 => format!("📷 {}", sonix_i18n::t!("photo")),
        n => format!("📷 {}", sonix_i18n::t!("photosCount", { "count": n })),
    }
}

/// The group's photo, or a generic group icon for a group without one.
#[cfg(mobile)]
async fn group_avatar(node: &Node, topic_id: TopicId) -> String {
    const GENERIC_GROUP_AVATAR: &str = concat!(
        "data:image/png;base64,",
        include_str!("group-avatar.png.base64")
    );
    node.get_group_info(topic_id)
        .await
        .ok()
        .flatten()
        .and_then(|info| info.image)
        .filter(|image| image.starts_with("data:image/"))
        .unwrap_or_else(|| GENERIC_GROUP_AVATAR.to_string())
}

/// How many people besides us are in the group, if that can be told.
#[cfg(mobile)]
async fn group_recipient_count(node: &Node, topic: TopicId) -> Option<u32> {
    let chat_id = ChatId::from_topic_id(topic);
    match node.get_group_members(chat_id).await {
        Ok(members) => Some(members.len().saturating_sub(1) as u32),
        Err(err) => {
            log::error!("Failed to load the members of {topic}: {err:?}");
            None
        }
    }
}

/// Resolves the latest group name for `topic_id`, falling back to a localized
/// "New group" placeholder when there's no `GroupInfo` op yet or the name is
/// empty. Used in chat-message notifications (as the MessagingStyle conversation
/// title) and in auth-control notifications (as the title for group
/// invites/adds). Mobile-only: desktop notifications use neither MessagingStyle
/// nor the auth-control variant.
#[cfg(mobile)]
async fn group_title(node: &Node, topic_id: TopicId) -> String {
    match node.get_group_info(topic_id).await {
        Ok(Some(info)) if !info.name.is_empty() => info.name,
        Ok(_) => sonix_i18n::t!("newGroup"),
        Err(err) => {
            log::error!("Failed to look up group info for notification: {err:?}");
            sonix_i18n::t!("newGroup")
        }
    }
}

/// Build the user-facing notification for a p2panda auth/control op
/// (GroupControl: Create/Add/Remove/Promote/Demote), whose data lives in the
/// header's auth extension.
///
/// Only being added to a group is announced. Signal draws the line in the
/// same place: every other membership change — someone else joining or
/// leaving, being removed oneself, an admin change — is written into the
/// conversation and never onto the shade, and the acceptance of a request is
/// not an event its sender hears about at all.
///
/// Mobile-only: on desktop we don't surface these as system notifications —
/// the chat-list row already reflects the auth event reactively.
#[cfg(any(mobile, test))]
async fn auth_control_op_notification(
    node: &Node,
    header: &Header,
    topic: TopicId,
    sender_device_id: DeviceId,
    id: i32,
) -> Option<NotificationData> {
    type GroupAction = p2panda_auth::group::GroupAction<p2panda_core::VerifyingKey>;

    let action = &dashchat_node::membership::membership_action(header)?;

    let target_is_me = |member: &p2panda_auth::group::GroupMember<p2panda_core::VerifyingKey>| {
        matches!(
            member,
            p2panda_auth::group::GroupMember::Individual(pk) if DeviceId::from(*pk) == node.device_id()
        )
    };

    // Whoever accepts our contact request admits us to the direct chat space
    // they created, which is not a group at all.
    if is_direct_chat_with(node, topic, sender_device_id).await {
        return None;
    }

    let added_me = match action {
        GroupAction::Create { initial_members } => {
            initial_members.iter().any(|(m, _)| target_is_me(m))
        }
        GroupAction::Add { member, .. } => target_is_me(member),
        GroupAction::Remove { .. } | GroupAction::Promote { .. } | GroupAction::Demote { .. } => {
            false
        }
    };
    if !added_me {
        return None;
    }

    let sender_agent_id = node.lookup_contact(sender_device_id).await.ok().flatten();
    let sender_profile = match sender_agent_id {
        Some(agent_id) => node.projection.get_profile(agent_id).await.ok().flatten(),
        None => None,
    };
    let sender_name = sender_profile
        .as_ref()
        .map(|profile| profile.name.clone())
        .filter(|name| !name.is_empty());
    let (sender_avatar, sender_letter_tile) =
        notification_avatar::notification_avatar(sender_profile);
    #[cfg(mobile)]
    let sender_id = conversation_sender_id(sender_agent_id, sender_name.is_some());

    // Signal writes the add into the group's thread, as a line from whoever
    // added us.
    let data = NotificationData {
        id,
        title: Some(
            sender_name
                .clone()
                .unwrap_or_else(|| sonix_i18n::t!("newMessage")),
        ),
        body: Some(match &sender_name {
            Some(name) => sonix_i18n::t!("someoneAddedYouToTheGroup", { "name": name }),
            None => sonix_i18n::t!("someoneAddedYouToTheGroupNoName"),
        }),
        icon: Some("ic_stat_icon".to_string()),
        large_icon_bytes: sender_avatar,
        large_icon_letter_tile: sender_letter_tile,
        group: Some(topic.to_hex()),
        route: Some(format!("/group-chat/{}", topic.to_hex())),
        ..Default::default()
    };
    #[cfg(mobile)]
    let data = in_conversation_thread(node, topic, topic.into(), false, sender_id, data).await;

    Some(data)
}

#[cfg(mobile)]
pub fn new_message_generic_notification() -> NotificationData {
    NotificationData {
        title: Some(sonix_i18n::t!("youHaveANewMessage")),
        body: None,
        icon: Some("ic_stat_icon".to_string()),
        ..Default::default()
    }
}

/// Derive a stable 32-bit notification id from a 32-byte identifier — either
/// an operation hash (per-op id; replaces on iOS / updates the same notif on
/// Android) or a topic id (Android MessagingStyle, so successive messages
/// accumulate into the same conversation thread). The first four bytes are
/// interpreted as a little-endian i32.
fn stable_notification_id(id_bytes: &[u8]) -> anyhow::Result<i32> {
    let bytes: [u8; 4] = id_bytes
        .get(..4)
        .context("id_bytes is shorter than 4 bytes")?
        .try_into()?;
    Ok(i32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use dashchat_node::testing::{PollConfig, TestMailbox, TestNode};
    use dashchat_node::{AddContactResult, AsBody, ChatId, NodeConfig, Profile};
    use p2panda::operation::LogId;

    use super::*;

    /// Publish `text` in `chat` on `node` and return the operation the way
    /// the sync loop hands it to the builder.
    async fn message_op(node: &TestNode, chat: ChatId, text: &str) -> (Header, Payload) {
        let header = node.send_message(chat, text, None, None).await.unwrap();
        let op = node
            .op_store
            .get_log(&node.device_id(), &LogId::from(chat), None)
            .await
            .unwrap()
            .into_iter()
            .find(|op| op.hash == header.hash());
        let payload = match op {
            Some(op) => Payload::try_from_body(&op.body.unwrap().unwrap()).unwrap(),
            None => preaccept_payload(node, chat, &header).await,
        };
        (header, payload)
    }

    /// The payload of an operation `node` wrote before its request was
    /// accepted, which the sync loop hands over unwrapped.
    async fn preaccept_payload(node: &TestNode, chat: ChatId, header: &Header) -> Payload {
        let ops = node.preaccept_chat_ops(chat).await.unwrap();
        let (_, op) = ops
            .into_iter()
            .find(|(op_header, _)| op_header.hash() == header.hash())
            .unwrap();
        Payload::Chat(op.unwrap().payload)
    }

    async fn wait_until_member(node: &TestNode, chat: ChatId) {
        PollConfig::seconds(20)
            .wait_for(|| async {
                let members = node.space_members(chat.into()).await.unwrap();
                members
                    .iter()
                    .any(|(member, _)| *member == node.device_id())
                    .then_some(())
                    .ok_or("not admitted to the chat yet")
            })
            .await
            .unwrap();
    }

    /// Someone whose code we scanned writes to us before their acceptance
    /// has reached us. The chat already shows their message, so it must be
    /// announced, titled with the name their code carried (DASH-CHAT-4W).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "TODO: pre-accept: the requester cannot publish into the direct chat space before the acceptor creates it"]
    async fn announces_a_message_from_someone_we_scanned() {
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let bob = TestNode::new(NodeConfig::testing(), "bob")
            .await
            .add_mailbox(&mailbox)
            .await;
        bob.set_profile(Profile {
            name: "Bob".to_string(),
            surname: None,
            avatar: None,
            about: None,
        })
        .await
        .unwrap();

        // Bob never accepts, so no acceptance ever arrives. Alice admits him
        // to the chat she created all the same, and from then on he can write.
        let bob_code = bob.create_add_contact_qr_code().await.unwrap();
        let AddContactResult::NewRequest(chat) = alice.add_contact(bob_code).await.unwrap() else {
            panic!("alice had already asked bob");
        };
        wait_until_member(&bob, chat).await;

        let (header, payload) = message_op(&bob, chat, "are you there?").await;
        let data = build_notification_data(&alice, chat.into(), &header, Some(&payload))
            .await
            .expect("bob's message is announced");
        assert_eq!(data.title.as_deref(), Some("Bob"));
        assert_eq!(data.body.as_deref(), Some("are you there?"));
    }

    /// Alice creates a group with us in it. The sync loop hands us her
    /// membership operation bare, and that alone is announced.
    #[tokio::test(flavor = "multi_thread")]
    async fn announces_being_added_to_a_group() {
        crate::i18n::init_i18n();
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let bob = TestNode::new(NodeConfig::testing(), "bob")
            .await
            .add_mailbox(&mailbox)
            .await;
        alice
            .set_profile(Profile {
                name: "Alice".to_string(),
                surname: None,
                avatar: None,
                about: None,
            })
            .await
            .unwrap();

        alice
            .behavior()
            .initiate_and_establish_contact(&bob)
            .await
            .unwrap();

        let group = alice
            .create_chat_group(std::collections::BTreeMap::from([(
                *bob.device_id(),
                p2panda_auth::Access::write(),
            )]))
            .await
            .unwrap();
        let header = alice
            .get_group_control_ops(group)
            .await
            .unwrap()
            .into_iter()
            .map(|op| op.header)
            .find(|header| {
                dashchat_node::membership::membership_action(header).is_some_and(|action| {
                    dashchat_node::membership::action_adds_member(&action, bob.device_id())
                })
            })
            .expect("alice published an operation admitting bob");

        let data = build_notification_data(&bob, group.into(), &header, None)
            .await
            .expect("being added is announced");
        assert_eq!(data.title.as_deref(), Some("Alice"));
        assert_eq!(data.body.as_deref(), Some("Alice added you to the group."));
        assert_eq!(
            data.route.as_deref(),
            Some(format!("/group-chat/{}", group.to_hex()).as_str())
        );
    }

    /// Alice accepts Bob's contact request, which admits his device to their
    /// direct chat's space. That is a chat, not a group, so the membership
    /// operation the sync loop hands Bob must announce nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn stays_silent_for_a_contact_accepting_us() {
        crate::i18n::init_i18n();
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let bob = TestNode::new(NodeConfig::testing(), "bob")
            .await
            .add_mailbox(&mailbox)
            .await;
        alice
            .set_profile(Profile {
                name: "Alice".to_string(),
                surname: None,
                avatar: None,
                about: None,
            })
            .await
            .unwrap();

        alice
            .behavior()
            .initiate_and_establish_contact(&bob)
            .await
            .unwrap();

        let direct_chat = alice.direct_chat_with(&bob).await;
        let header = alice
            .get_group_control_ops(direct_chat)
            .await
            .unwrap()
            .into_iter()
            .map(|op| op.header)
            .find(|header| {
                dashchat_node::membership::membership_action(header).is_some_and(|action| {
                    dashchat_node::membership::action_adds_member(&action, bob.device_id())
                })
            })
            .expect("alice published an operation admitting bob to their direct chat");

        if let Some(data) = build_notification_data(&bob, direct_chat.into(), &header, None).await {
            panic!(
                "being admitted to a direct chat is not a group invite, yet it announced {:?}",
                data.body
            );
        }
    }

    /// Someone who scanned our code, and whom we have not accepted, writes to
    /// us. Their request is theirs to make, so nothing is announced.
    #[tokio::test(flavor = "multi_thread")]
    async fn stays_silent_for_someone_who_scanned_us() {
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let carol = TestNode::new(NodeConfig::testing(), "carol")
            .await
            .add_mailbox(&mailbox)
            .await;

        let alice_code = alice.create_add_contact_qr_code().await.unwrap();
        let AddContactResult::NewRequest(chat) = carol.add_contact(alice_code).await.unwrap()
        else {
            panic!("carol had already asked alice");
        };
        PollConfig::seconds(20)
            .wait_for(|| async {
                match alice.direct_chat_id(carol.device_id()).await.unwrap() {
                    Some(known) if known == chat => Ok(()),
                    _ => Err("carol's request has not reached alice yet"),
                }
            })
            .await
            .unwrap();

        let (header, payload) = message_op(&carol, chat, "hello?").await;
        let data = build_notification_data(&alice, chat.into(), &header, Some(&payload)).await;
        assert!(data.is_none(), "announced: {data:?}");
    }

    /// Carol scans our code, we accept her, and she writes. Her request and
    /// her message are announced under one route and one thread, although
    /// the chat's operations moved to a space in between.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_direct_chat_is_announced_under_one_route_through_its_acceptance() {
        crate::i18n::init_i18n();
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let carol = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "carol")
            .await
            .add_mailbox(&mailbox)
            .await;
        let alice_code = alice.create_add_contact_qr_code().await.unwrap();
        let inbox = alice.local_store.get_advertised_inbox_topics().await;
        let inbox = *inbox.unwrap().first().unwrap().topic;
        let AddContactResult::NewRequest(chat) = carol.add_contact(alice_code).await.unwrap()
        else {
            panic!("carol had already asked alice");
        };
        let (header, payload) = inbox_op(&alice, carol.device_id(), inbox, 0).await;
        let request = build_notification_data(&alice, inbox, &header, Some(&payload))
            .await
            .expect("carol's request is announced");

        let space = alice.accept_contact(carol.agent_id()).await.unwrap();
        assert_ne!(space, chat);
        wait_until_member(&carol, space).await;
        let (header, payload) = message_op(&carol, space, "hello!").await;
        let message = build_notification_data(&alice, space.into(), &header, Some(&payload))
            .await
            .expect("carol's message is announced");

        let named = format!("direct:{}", carol.device_id().to_hex());
        assert_eq!(request.route, Some(format!("/direct-chats/{named}")));
        assert_eq!(message.route, request.route);
        assert_eq!(message.group, Some(named));
    }

    /// The `index`th operation `author` wrote into `inbox`, once it has
    /// reached `node`, the way the sync loop hands it to the builder.
    async fn inbox_op(
        node: &TestNode,
        author: DeviceId,
        inbox: TopicId,
        index: usize,
    ) -> (Header, Payload) {
        let log_id = dashchat_node::topic::contact_requests_log_id(inbox);
        PollConfig::seconds(30)
            .wait_for(|| async {
                let log = node.op_store.get_log(&author, &log_id, None).await.unwrap();
                (log.len() > index)
                    .then_some(())
                    .ok_or("the operation has not arrived")
            })
            .await
            .unwrap();
        let op = node
            .op_store
            .get_log(&author, &log_id, None)
            .await
            .unwrap()
            .swap_remove(index);
        let payload = Payload::try_from_body(&op.body.unwrap().unwrap()).unwrap();
        (op.header, payload)
    }

    /// Bob scans our code, his request expires unanswered and he scans it
    /// again. We accept him before his second request is handed to the
    /// builder: he is our contact by then, so it is not a new one to announce.
    #[tokio::test(flavor = "multi_thread")]
    async fn announces_a_contact_request_only_once() {
        let config = NodeConfig::testing().no_p2p();
        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(config.clone(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let mut bob_config = config;
        bob_config.contact_code_expiry = chrono::Duration::zero();
        let bob = TestNode::new(bob_config, "bob")
            .await
            .add_mailbox(&mailbox)
            .await;

        let alice_code = alice.create_add_contact_qr_code().await.unwrap();
        let inbox = *alice
            .local_store
            .get_advertised_inbox_topics()
            .await
            .unwrap()
            .first()
            .unwrap()
            .topic;

        for _ in 0..2 {
            let AddContactResult::NewRequest(_) =
                bob.add_contact(alice_code.clone()).await.unwrap()
            else {
                panic!("bob's request had not expired");
            };
        }

        let (header, payload) = inbox_op(&alice, bob.device_id(), inbox, 0).await;
        build_notification_data(&alice, inbox, &header, Some(&payload))
            .await
            .expect("bob's request is announced");

        alice.accept_contact(bob.agent_id()).await.unwrap();

        let (header, payload) = inbox_op(&alice, bob.device_id(), inbox, 1).await;
        let data = build_notification_data(&alice, inbox, &header, Some(&payload)).await;
        assert!(data.is_none(), "announced a second time: {data:?}");
    }

    #[test]
    fn stable_notification_id_uses_first_four_bytes_little_endian() {
        let bytes = [0x01, 0x02, 0x03, 0x04, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(
            stable_notification_id(&bytes).unwrap(),
            i32::from_le_bytes([0x01, 0x02, 0x03, 0x04])
        );
    }

    #[test]
    fn stable_notification_id_is_stable_across_calls() {
        let bytes = [0xAB; 32];
        let a = stable_notification_id(&bytes).unwrap();
        let b = stable_notification_id(&bytes).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn stable_notification_id_errors_on_short_input() {
        assert!(stable_notification_id(&[]).is_err());
        assert!(stable_notification_id(&[0x01, 0x02, 0x03]).is_err());
    }
}
