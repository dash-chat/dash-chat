// Links TauriNotificationService, the principal class in Info.plist, out of
// libapp.a: iOS only looks it up by name.
extern void tauri_plugin_notification_service(void);
void (*tauri_plugin_notification_service_link)(void) = tauri_plugin_notification_service;
