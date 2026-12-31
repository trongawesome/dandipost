//! Dandipost desktop app: a thin Tauri shell over `dandipost-core`.

pub mod agent_commands;
pub mod ai_commands;
pub mod app_commands;
pub mod assistant_setup_commands;
pub mod automation_commands;
pub mod calendar_commands;
pub mod changes;
pub mod channel_commands;
pub mod commands;
pub mod composer_commands;
pub mod glass;
pub mod lang;
pub mod notifier;
pub mod plug_commands;
pub mod relay_commands;
pub mod reply_commands;
pub mod sync_commands;
pub mod terminal_command_commands;
pub mod update_commands;
pub mod updates;
pub mod workspace_commands;

use std::sync::Mutex;

use dandipost_core::Dandipost;
use tauri::async_runtime::JoinHandle;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tokio::sync::watch;

/// Background work started at launch for the shown workspace: the change
/// watcher and the local API. Both stop when `stop` is set to true. The
/// schedulers and notifications of every workspace are in
/// [`workspace_commands::Runners`].
#[derive(Default)]
pub struct Background(Mutex<Option<Running>>);

struct Running {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Background {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start<R: tauri::Runtime>(&self, app: &AppHandle<R>, dandipost: &Dandipost) {
        let (stop, rx) = watch::channel(false);
        let local_api = tauri::async_runtime::spawn(automation_commands::run_local_api(
            dandipost.clone(),
            rx.clone(),
        ));
        let handle = app.clone();
        let watcher = tauri::async_runtime::spawn(changes::watch_changes(
            dandipost.clone(),
            rx,
            changes::POLL_EVERY,
            move || {
                let _ = handle.emit(changes::CHANGED_EVENT, ());
            },
        ));
        *self.slot() = Some(Running {
            stop,
            tasks: vec![watcher, local_api],
        });
    }

    /// Tells both to stop, and returns them to wait for.
    fn stopping(&self) -> Vec<JoinHandle<()>> {
        let running = self.slot().take();
        running.map_or_else(Vec::new, |r| {
            let _ = r.stop.send(true);
            r.tasks
        })
    }

    async fn stop(&self) {
        workspace_commands::finish(self.stopping()).await;
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    let updatable = updates::is_configured(context.config());
    let mut builder = tauri::Builder::default();
    if updatable {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        // Closing the window hides it: the scheduler keeps running and the
        // Dock icon (the tray icon on Windows and Linux) brings the window
        // back or quits.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            CHECK_FOR_UPDATES => open_updates(app),
            WHATS_NEW => {
                show_main_window(app);
                let _ = app.emit(updates::WHATS_NEW_EVENT, ());
            }
            _ => {}
        })
        .setup(move |app| {
            // The workspace the window shows (Additions 0.17); every
            // workspace's scheduler runs below.
            let workspaces = dandipost_core::Workspaces::from_env();
            // First of all: an empty folder means someone new.
            let launch = dandipost_core::updates::note_launch(
                workspaces.root(),
                &app.package_info().version,
            );
            // The interface language the page last chose, for the tray,
            // notifications and the dialog below.
            lang::set_current(lang::resolve(&lang::saved_choice(workspaces.root())));
            let shown = workspace_commands::shown_workspace(&workspaces);
            let dir = shown.path.clone();
            let dandipost = match Dandipost::open(&dir) {
                Ok(p) => p,
                Err(dandipost_core::Error::NewerData) => {
                    // A newer Dandipost changed this data: say so plainly and
                    // quit, leaving the data as it is.
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    for w in app.webview_windows().values() {
                        let _ = w.hide();
                    }
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(lang::core(dandipost_core::error::NEWER_DATA_MESSAGE))
                        .title("Dandipost")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
                Err(e) => {
                    return Err(format!(
                        "Could not open Dandipost's data in {}: {e}",
                        dir.display()
                    )
                    .into());
                }
            };

            // Media thumbnails load through the asset protocol. Only the
            // shown workspace's media folder is allowed (the app restarts
            // when another workspace is shown); nothing is allowed in the
            // configuration file.
            let media = dir.join("media");
            let media = media.canonicalize().unwrap_or(media);
            app.asset_protocol_scope().allow_directory(&media, true)?;

            let background = Background::default();
            background.start(app.handle(), &dandipost);

            // Every workspace's scheduler, desktop and email notifications;
            // a click opens what it is about.
            let runners = {
                let targets = std::sync::Arc::new(notifier::Targets::default());
                notifier::on_click(app.handle(), targets.clone());
                let sink = std::sync::Arc::new(notifier::SystemSink {
                    app: app.handle().clone(),
                    targets,
                });
                let handle = app.handle().clone();
                let on_state: workspace_commands::OnSchedulerState =
                    std::sync::Arc::new(move || {
                        let _ = handle.emit(workspace_commands::SCHEDULER_STATE_EVENT, ());
                    });
                workspace_commands::start_all(workspaces, &shown, &dandipost, sink, on_state)
            };

            // The window in the saved theme's colours before the page paints.
            app_commands::apply_theme(app.handle(), dandipost.theme().unwrap_or_default());

            app.manage(updates::Updates::new(updatable, runners.root(), launch));
            #[cfg(target_os = "macos")]
            if updatable || cfg!(whats_new) {
                set_app_menu(app.handle(), updatable)?;
            }

            // On a Mac the Dock icon does all of this already.
            if cfg!(not(target_os = "macos")) {
                create_tray(app.handle())?;
            }

            app.manage(agent_commands::AgentState::new(dir.clone()));
            app.manage(dandipost);
            app.manage(runners);
            app.manage(background);
            updates::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::providers,
            commands::channels,
            commands::add_channel,
            commands::remove_channel,
            commands::create_post,
            commands::update_post,
            commands::delete_post,
            commands::get_post,
            commands::list_posts,
            commands::import_media,
            commands::list_media,
            commands::media_extensions,
            commands::delete_media,
            commands::scheduler_status,
            commands::late_posts,
            commands::resolve_late,
            commands::platform_posts,
            commands::link_platform_post,
            commands::mark_not_published,
            commands::edit_live_post,
            commands::late_window_minutes,
            commands::set_late_window_minutes,
            commands::set_channel_disabled,
            commands::attempts,
            commands::begin_connect,
            commands::begin_server_connect,
            commands::finish_connect,
            commands::finish_connect_with_url,
            commands::cancel_connect,
            commands::choose_accounts,
            commands::oauth_app,
            commands::granted_options,
            commands::media_bucket,
            commands::set_media_bucket,
            commands::test_media_bucket,
            commands::clear_media_bucket,
            commands::validate_post,
            commands::predict_send_from,
            commands::run_provider_tool,
            commands::search_mentions,
            commands::validate_post_all,
            commands::save_thread,
            commands::post_family,
            commands::disconnect_channel,
            commands::held_by,
            commands::held_count,
            commands::sign_in_page_url,
            commands::set_sign_in_page_url,
            commands::channel_analytics,
            commands::post_analytics,
            commands::create_series,
            commands::get_series,
            commands::list_series,
            commands::update_series,
            commands::stop_series,
            commands::copy_post,
            commands::set_post_tags,
            commands::list_tags,
            commands::save_tag,
            commands::delete_tag,
            commands::list_templates,
            commands::save_template,
            commands::delete_template,
            commands::list_signatures,
            commands::save_signature,
            commands::delete_signature,
            commands::list_sets,
            commands::save_set,
            commands::delete_set,
            channel_commands::set_channel_name,
            channel_commands::set_channel_picture,
            channel_commands::set_time_slots,
            channel_commands::next_free_slot,
            channel_commands::customers,
            channel_commands::create_customer,
            channel_commands::rename_customer,
            channel_commands::delete_customer,
            channel_commands::set_channel_customer,
            ai_commands::ai_settings,
            ai_commands::set_ai_settings,
            ai_commands::clear_ai_settings,
            ai_commands::test_ai,
            ai_commands::set_image_ai_settings,
            ai_commands::clear_image_ai_settings,
            ai_commands::test_image_ai,
            ai_commands::ai_rewrite,
            ai_commands::ai_generate,
            ai_commands::ai_split,
            ai_commands::ai_image,
            ai_commands::detect_local_ai,
            ai_commands::apple_ai_status,
            ai_commands::ai_cancel,
            agent_commands::agent_info,
            agent_commands::agent_turn,
            agent_commands::agent_apply,
            agent_commands::agent_threads,
            agent_commands::agent_thread,
            agent_commands::save_agent_thread,
            agent_commands::delete_agent_thread,
            ai_commands::detect_ai_tools,
            assistant_setup_commands::assistant_setup_status,
            assistant_setup_commands::assistant_setup_add,
            assistant_setup_commands::assistant_setup_remove,
            terminal_command_commands::terminal_command_status,
            terminal_command_commands::terminal_command_add,
            terminal_command_commands::terminal_command_remove,
            app_commands::time_zone,
            app_commands::set_time_zone,
            app_commands::time_zones,
            app_commands::theme,
            app_commands::set_theme,
            app_commands::set_interface_language,
            app_commands::notification_settings,
            app_commands::set_notification_settings,
            app_commands::send_test_notification,
            app_commands::email_settings,
            app_commands::set_email_settings,
            app_commands::clear_email_settings,
            app_commands::send_test_email,
            automation_commands::feeds,
            automation_commands::save_feed,
            automation_commands::remove_feed,
            automation_commands::check_feed,
            automation_commands::webhooks,
            automation_commands::save_webhook,
            automation_commands::remove_webhook,
            automation_commands::test_webhook,
            automation_commands::webhook_deliveries,
            automation_commands::local_api_status,
            automation_commands::set_local_api,
            automation_commands::regenerate_local_api_token,
            automation_commands::upload_media_from_url,
            calendar_commands::query_posts,
            relay_commands::relay_status,
            relay_commands::relay_setup_guide,
            relay_commands::relay_connect,
            relay_commands::relay_update,
            relay_commands::relay_check,
            relay_commands::relay_remove,
            relay_commands::relay_forget,
            relay_commands::set_relay_auto,
            relay_commands::relay_route,
            calendar_commands::move_post,
            calendar_commands::search_media,
            composer_commands::media_support,
            composer_commands::set_media_details,
            composer_commands::link_shortener,
            composer_commands::set_link_shortener,
            composer_commands::clear_link_shortener,
            composer_commands::test_link_shortener,
            composer_commands::link_clicks,
            composer_commands::link_preview,
            workspace_commands::workspaces,
            workspace_commands::scheduler_problems,
            workspace_commands::create_workspace,
            workspace_commands::update_workspace,
            workspace_commands::switch_workspace,
            workspace_commands::delete_workspace,
            plug_commands::plug_support,
            plug_commands::plug_rules,
            plug_commands::save_plug_rule,
            plug_commands::remove_plug_rule,
            plug_commands::plug_activity,
            plug_commands::post_plugs,
            plug_commands::cancel_plug,
            reply_commands::reply_support,
            reply_commands::reply_rules,
            reply_commands::save_reply_rule,
            reply_commands::remove_reply_rule,
            reply_commands::reply_activity,
            reply_commands::reply_status,
            reply_commands::run_replies,
            reply_commands::set_reply_relay,
            sync_commands::sync_status,
            sync_commands::sync_computer_name,
            sync_commands::sync_turn_on,
            sync_commands::sync_turn_off,
            sync_commands::sync_now,
            sync_commands::sync_pairing_code,
            sync_commands::sync_join,
            sync_commands::sync_remove_this_computer,
            sync_commands::sync_remove_lost,
            sync_commands::sync_lost_computer,
            sync_commands::sync_lost_computer_done,
            sync_commands::sync_set_cloudflare_token,
            sync_commands::sync_kept_versions,
            sync_commands::sync_restore_previous,
            sync_commands::sync_discard_previous,
            sync_commands::sync_sending_from,
            sync_commands::sync_fetch_media,
            glass::glass_lay_out,
            update_commands::update_status,
            update_commands::update_check,
            update_commands::update_seen,
            update_commands::update_restart,
            update_commands::set_update_automatic,
            update_commands::whats_new_due,
            update_commands::whats_new_seen,
        ])
        .build(context)
        .expect("error while building Dandipost");

    app.run(|handle, event| match event {
        RunEvent::ExitRequested {
            code: Some(tauri::RESTART_EXIT_CODE),
            ..
        } => {
            if let Some(u) = handle.try_state::<updates::Updates>() {
                u.restarting();
            }
        }
        RunEvent::Exit => {
            shutdown(handle);
            updates::install_on_quit(handle);
        }
        // Clicking the Dock icon while the window is hidden.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(handle),
        _ => {}
    });
}

const CHECK_FOR_UPDATES: &str = "check-for-updates";
const WHATS_NEW: &str = "whats-new";

/// What the menus call the update: looking for one, or the one that is ready.
fn updates_label<R: tauri::Runtime>(app: &AppHandle<R>) -> String {
    use dandipost_core::updates::UpdateStatus;
    match app.state::<updates::Updates>().status() {
        UpdateStatus::Available { version } | UpdateStatus::Ready { version } => {
            lang::t("updates.menu.updateTo", &[("version", version.into())])
        }
        _ => lang::t("updates.menu.check", &[]),
    }
}

/// Shows the window with the update alert, and looks for an update.
fn open_updates(app: &AppHandle) {
    show_main_window(app);
    let _ = app.emit(updates::OPEN_EVENT, ());
    updates::send(app, dandipost_core::updates::UpdateEvent::Asked);
}

fn whats_new_item<R: tauri::Runtime>(app: &AppHandle<R>) -> tauri::Result<MenuItem<R>> {
    let label = lang::t("whatsNew.menu", &[]);
    MenuItem::with_id(app, WHATS_NEW, label, true, None::<&str>)
}

/// macOS: the standard menus, with Check for Updates… under About, and What's
/// New when this version has that screen.
#[cfg(target_os = "macos")]
fn set_app_menu<R: tauri::Runtime>(app: &AppHandle<R>, updatable: bool) -> tauri::Result<()> {
    let menu = Menu::default(app)?;
    let whats_new = whats_new_item(app)?;
    let check = MenuItem::with_id(
        app,
        CHECK_FOR_UPDATES,
        updates_label(app),
        true,
        None::<&str>,
    )?;
    if let Some(first) = menu.items()?.first().and_then(|i| i.as_submenu()) {
        if cfg!(whats_new) {
            first.insert(&whats_new, 1)?;
        }
        if updatable {
            first.insert(&check, 1)?;
        }
    }
    app.manage(AppMenuItems { check, whats_new });
    app.set_menu(menu)?;
    Ok(())
}

#[cfg(target_os = "macos")]
struct AppMenuItems<R: tauri::Runtime> {
    check: MenuItem<R>,
    whats_new: MenuItem<R>,
}

/// Gives the menus' own rows their words again. Menus change on the main
/// thread only when the words do: a download reports four times a second.
pub fn update_menu_changed<R: tauri::Runtime>(app: &AppHandle<R>) {
    static SHOWN: Mutex<String> = Mutex::new(String::new());
    let label = updates_label(app);
    let whats_new = lang::t("whatsNew.menu", &[]);
    let words = format!("{label}\n{whats_new}");
    {
        let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if *shown == words {
            return;
        }
        *shown = words;
    }
    #[cfg(target_os = "macos")]
    if let Some(item) = app.try_state::<AppMenuItems<R>>() {
        let _ = item.check.set_text(&label);
        let _ = item.whats_new.set_text(&whats_new);
    }
    rebuild_tray(app);
}

/// The tray menu, Open, updates, What's New and Quit, in the current interface language.
fn tray_menu<R: tauri::Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let open = MenuItem::with_id(app, "open", lang::t("tray.open", &[]), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", lang::t("tray.quit", &[]), true, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open])?;
    if app.state::<updates::Updates>().is_supported() {
        let label = updates_label(app);
        menu.append(&MenuItem::with_id(
            app,
            CHECK_FOR_UPDATES,
            label,
            true,
            None::<&str>,
        )?)?;
    }
    if cfg!(whats_new) {
        menu.append(&whats_new_item(app)?)?;
    }
    menu.append_items(&[&line, &quit])?;
    Ok(menu)
}

/// The menus in the interface language, after it changed.
pub fn retranslate_tray<R: tauri::Runtime>(app: &AppHandle<R>) {
    rebuild_tray(app);
    if app.try_state::<updates::Updates>().is_some() {
        update_menu_changed(app);
    }
}

/// Rebuilds the tray menu, where there is one.
fn rebuild_tray<R: tauri::Runtime>(app: &AppHandle<R>) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("dandipost"), tray_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// The tray icon of Windows and Linux: the only way back to a closed window
/// there.
fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = tray_menu(app)?;
    let mut tray = TrayIconBuilder::with_id("dandipost")
        .tooltip("Dandipost")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Stops every workspace's scheduler and the watcher, letting sends in
/// progress finish (a scheduler waits up to 30 seconds for them).
pub(crate) fn shutdown<R: tauri::Runtime>(handle: &AppHandle<R>) {
    let Some(bg) = handle.try_state::<Background>() else {
        return;
    };
    let mut tasks = bg.stopping();
    if let Some(runners) = handle.try_state::<workspace_commands::Runners>() {
        tasks.extend(runners.stop_all());
    }
    tauri::async_runtime::block_on(workspace_commands::finish(tasks));
}
