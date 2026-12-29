use super::{
    config::{ConfigDocument, MpvSchema},
    models::{SetupConfiguration, ToolId, ToolPreference, ToolsSnapshot},
};
use crate::{error::AppResult, tools::DesktopTools};
use tauri::{AppHandle, Emitter, State};

async fn changed(app: &AppHandle, _state: &DesktopTools) {
    let _ = app.emit("tools-changed", ());
}
#[tauri::command]
pub async fn tools_get(state: State<'_, DesktopTools>) -> AppResult<ToolsSnapshot> {
    state.manager()?.snapshot()
}

#[tauri::command]
pub async fn tools_check(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
) -> AppResult<()> {
    if tool.plugin() {
        return Err(crate::error::AppError::validation(
            "Plugins have no executable to check.",
        ));
    }
    state.manager()?.invalidate_tool_diagnostic(tool);
    state.manager()?.diagnostic(tool).await;
    changed(&app, &state).await;
    Ok(())
}
#[tauri::command]
pub async fn tools_set_preference(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
    preference: ToolPreference,
) -> AppResult<()> {
    state.manager()?.set_preference(tool, preference).await?;
    changed(&app, &state).await;
    Ok(())
}
#[tauri::command]
pub async fn tools_install(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
) -> AppResult<()> {
    let result = state.manager()?.install_latest(tool).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn tools_activate(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
    package_id: String,
) -> AppResult<()> {
    state.manager()?.activate(tool, &package_id).await?;
    if !tool.plugin() {
        state.manager()?.diagnostic(tool).await;
    }
    changed(&app, &state).await;
    Ok(())
}
#[tauri::command]
pub async fn tools_rollback(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
) -> AppResult<()> {
    state.manager()?.rollback(tool).await?;
    if !tool.plugin() {
        state.manager()?.diagnostic(tool).await;
    }
    changed(&app, &state).await;
    Ok(())
}
#[tauri::command]
pub async fn tools_repair(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    package_id: String,
) -> AppResult<()> {
    let result = state.manager()?.repair(&package_id).await;
    if result.is_ok() {
        let snapshot = state.manager()?.snapshot()?;
        if let Some(tool) = snapshot.tools.iter().find(|tool| {
            !tool.id.plugin()
                && tool.preference.source == super::models::ToolSource::Managed
                && tool.preference.active.as_deref() == Some(&package_id)
        }) {
            state.manager()?.diagnostic(tool.id).await;
        }
    }
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_setup(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    configuration: SetupConfiguration,
    directory: Option<String>,
) -> AppResult<()> {
    let result = state
        .manager()?
        .setup(configuration, directory.as_deref())
        .await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_config_files(state: State<'_, DesktopTools>) -> AppResult<Vec<String>> {
    state.manager()?.config_files()
}
#[tauri::command]
pub async fn mpv_config_read(
    state: State<'_, DesktopTools>,
    name: String,
) -> AppResult<ConfigDocument> {
    state.manager()?.config_document(&name)
}
#[tauri::command]
pub async fn mpv_config_save(
    state: State<'_, DesktopTools>,
    name: String,
    text: String,
    revision: String,
) -> AppResult<ConfigDocument> {
    state
        .manager()?
        .save_config_document(&name, &text, &revision)
        .await
}
#[tauri::command]
pub async fn mpv_config_import(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    directory: String,
) -> AppResult<()> {
    let result = state.manager()?.import_config(&directory).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_config_undo_import(
    app: AppHandle,
    state: State<'_, DesktopTools>,
) -> AppResult<()> {
    let result = state.manager()?.undo_import().await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_script_add(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    path: String,
) -> AppResult<()> {
    let result = state.manager()?.add_script(&path).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_script_enable(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    name: String,
    enabled: bool,
) -> AppResult<()> {
    let result = state.manager()?.enable_script(&name, enabled).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_script_delete(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    name: String,
) -> AppResult<()> {
    let result = state.manager()?.delete_script(&name).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_plugin_copy_delete(
    app: AppHandle,
    state: State<'_, DesktopTools>,
    tool: ToolId,
) -> AppResult<()> {
    let result = state.manager()?.delete_plugin_copy(tool).await;
    changed(&app, &state).await;
    result
}
#[tauri::command]
pub async fn mpv_open_configuration_directory(
    state: State<'_, DesktopTools>,
    scripts: bool,
) -> AppResult<()> {
    let directory = state.manager()?.configuration_directory(scripts)?;
    tokio::task::spawn_blocking(move || open::that_detached(directory))
        .await
        .map_err(|error| crate::error::AppError::internal(error.to_string()))?
        .map_err(|error| crate::error::AppError::validation(error.to_string()))
}
#[tauri::command]
pub async fn mpv_options(state: State<'_, DesktopTools>) -> AppResult<MpvSchema> {
    state.manager()?.mpv_schema().await
}
