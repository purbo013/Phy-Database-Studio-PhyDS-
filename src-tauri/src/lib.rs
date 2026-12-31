pub mod admin;
pub mod backup;
pub mod commands;
pub mod compare;
pub mod connection;
pub mod ddl;
pub mod drivers;
pub mod error;
pub mod http_bridge;
pub mod http_tunnel;
pub mod import_export;
pub mod models;
pub mod query;
pub mod security;
pub mod ssh;
pub mod storage;
pub mod transfer;
pub mod vpn;

use std::sync::Arc;
use tauri::{Manager, RunEvent};

use commands::AppState;
use connection::SessionManager;
use query::QueryCancelRegistry;
use security::CredentialVault;
use storage::LocalStore;

/// One-time copy of data written under the pre-rename identifier (`com.dbeditor.workbench`).
/// The old files are left untouched so the migration can never lose data.
fn migrate_legacy_app_data(
    app_data_dir: &std::path::Path,
    meta_db_path: &std::path::Path,
    known_hosts_path: &std::path::Path,
) {
    let Some(parent) = app_data_dir.parent() else {
        return;
    };
    let legacy_dir = parent.join("com.dbeditor.workbench");
    if !legacy_dir.is_dir() || meta_db_path.exists() {
        return;
    }
    if std::fs::create_dir_all(app_data_dir).is_err() {
        return;
    }
    for (from, to) in [
        ("dbeditor_meta.sqlite", meta_db_path.to_path_buf()),
        ("dbeditor_meta.sqlite-wal", app_data_dir.join("phyds_meta.sqlite-wal")),
        ("dbeditor_meta.sqlite-shm", app_data_dir.join("phyds_meta.sqlite-shm")),
        ("known_hosts", known_hosts_path.to_path_buf()),
    ] {
        let src = legacy_dir.join(from);
        if src.is_file() && !to.exists() {
            let _ = std::fs::copy(&src, &to);
        }
    }
    tracing::info!("Migrated local data from the legacy DbEditor directory.");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("phyds"));

            let meta_db_path = app_data_dir.join("phyds_meta.sqlite");
            let known_hosts_path = app_data_dir.join("known_hosts");

            migrate_legacy_app_data(&app_data_dir, &meta_db_path, &known_hosts_path);

            let store = tauri::async_runtime::block_on(LocalStore::init(&meta_db_path))
                .expect("Failed to initialize local SQLite metadata store");

            let shared_state = Arc::new(AppState {
                store: Arc::new(store),
                vault: CredentialVault::new_os_vault(),
                sessions: Arc::new(SessionManager::new(known_hosts_path, app_data_dir.clone())),
                cancel_registry: QueryCancelRegistry::default(),
                import_progress: std::sync::Mutex::new(std::collections::HashMap::new()),
                transfer_progress: std::sync::Mutex::new(std::collections::HashMap::new()),
            });

            #[cfg(debug_assertions)]
            http_bridge::spawn_loopback_bridge(shared_state.clone());

            app.manage(shared_state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_connection_groups,
            commands::save_connection_group,
            commands::delete_connection_group,
            commands::list_connection_profiles,
            commands::save_connection_profile,
            commands::export_connections_encrypted,
            commands::import_connections_encrypted,
            commands::generate_http_tunnel_script,
            commands::duplicate_connection_profile,
            commands::delete_connection_profile,
            commands::test_ssh_config,
            commands::detect_vpn_tools,
            commands::test_vpn_config,
            commands::test_connection_config,
            commands::connect_profile,
            commands::disconnect_session,
            commands::list_active_sessions,
            commands::list_databases,
            commands::list_schemas,
            commands::list_schema_objects,
            commands::get_table_structure,
            commands::get_table_indexes,
            commands::get_table_constraints,
            commands::get_table_relations,
            commands::check_sql_risk,
            commands::extract_statement_at_cursor,
            commands::execute_sql,
            commands::cancel_running_query,
            commands::begin_transaction,
            commands::commit_transaction,
            commands::rollback_transaction,
            commands::preview_table_data,
            commands::preview_filter_sql,
            commands::generate_table_crud_sql,
            commands::apply_table_crud,
            commands::export_schema_sql,
            commands::export_rows_to_file,
            commands::list_query_history,
            commands::toggle_history_favorite,
            commands::clear_query_history,
            commands::list_sql_snippets,
            commands::save_sql_snippet,
            commands::delete_sql_snippet,
            commands::list_saved_queries,
            commands::save_named_query,
            commands::get_app_settings,
            commands::save_app_settings,
            commands::list_app_logs,
            commands::append_app_log,
            commands::clear_app_logs,
            commands::generate_create_table_ddl,
            commands::generate_alter_table_ddl,
            commands::create_database,
            commands::drop_database_object,
            commands::inspect_object_ddl,
            commands::get_erd_diagram,
            commands::get_server_monitor,
            commands::kill_server_process,
            commands::list_db_users,
            commands::get_user_grants,
            commands::generate_create_user_sql,
            commands::generate_drop_user_sql,
            commands::generate_privilege_sql,
            commands::preview_data_import,
            commands::execute_data_import,
            commands::cancel_data_import,
            commands::get_import_progress,
            commands::list_import_templates,
            commands::save_import_template,
            commands::delete_import_template,
            commands::execute_rich_export,
            commands::detect_native_backup_tools,
            commands::run_database_backup,
            commands::run_database_restore,
            commands::run_schema_compare,
            commands::run_data_compare,
            commands::execute_sync_sql,
            commands::list_compare_profiles,
            commands::save_compare_profile,
            commands::delete_compare_profile,
            commands::preview_data_transfer,
            commands::execute_data_transfer,
            commands::cancel_data_transfer,
            commands::get_transfer_progress,
            commands::list_workspace_sessions,
            commands::save_workspace_session,
            commands::delete_workspace_session,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Phy Database Studio (PhyDS) Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                tauri::async_runtime::block_on(state.sessions.disconnect_all());
            }
        }
    });
}
