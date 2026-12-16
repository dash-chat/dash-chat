use crate::node::AppNodeManager;
use dashchat_node::ChatId;
use dashchat_node::GroupInfo;
use tauri::State;

#[tauri::command]
pub async fn get_group_info(
    chat_id: ChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Option<GroupInfo>, String> {
    let node = app_node_manager.get().await?;
    Ok(node
        .get_group_info(chat_id.into())
        .await
        .map_err(|e| e.to_string())?)
}
