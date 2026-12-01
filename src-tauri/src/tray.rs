//! Menubar (tray) icon + menu.

use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

use crate::{state, AppState};

/// Transparent PixelVault mark, rendered as a template so macOS tints it to
/// match the menu bar (light/dark).
const TRAY_ICON_PNG: &[u8] = include_bytes!("../icons/tray.png");

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let remaining = app.state::<AppState>().trial.remaining();

    let status = MenuItemBuilder::with_id("status", "PixelVault — watching clipboard")
        .enabled(false)
        .build(app)?;
    let account = MenuItemBuilder::with_id("account", "Not signed in")
        .enabled(false)
        .build(app)?;
    let counter = MenuItemBuilder::with_id(
        "counter",
        format!("Free uploads left: {}/{}", remaining, state::FREE_UPLOAD_LIMIT),
    )
    .enabled(false)
    .build(app)?;
    let recent_header = MenuItemBuilder::with_id("recent-header", "Recent uploads (click to copy)")
        .enabled(false)
        .build(app)?;

    // Pre-create fixed slots; `crate::refresh_recent` fills/enables them.
    let mut recent_items = Vec::with_capacity(state::RECENT_LIMIT);
    for i in 0..state::RECENT_LIMIT {
        let item = MenuItemBuilder::with_id(format!("recent-{i}"), "—")
            .enabled(false)
            .build(app)?;
        recent_items.push(item);
    }

    // "Delete an upload": recent uploads that can be deleted now (anonymous ones
    // with their token, signed-in ones while their account is signed in). Same
    // fixed-slot scheme; the submenu is disabled while nothing is deletable.
    let mut delete_items = Vec::with_capacity(state::RECENT_LIMIT);
    for i in 0..state::RECENT_LIMIT {
        let item = MenuItemBuilder::with_id(format!("delete-{i}"), "—")
            .enabled(false)
            .build(app)?;
        delete_items.push(item);
    }
    let mut delete_builder = SubmenuBuilder::with_id(app, "delete-menu", "Delete an upload");
    for item in &delete_items {
        delete_builder = delete_builder.item(item);
    }
    let delete_menu = delete_builder.enabled(false).build()?;

    let toggle = MenuItemBuilder::with_id("toggle", "Pause watching").build(app)?;
    let settings = MenuItemBuilder::with_id("settings", "Account & Settings…").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit PixelVault").build(app)?;

    let mut builder = MenuBuilder::new(app)
        .item(&status)
        .item(&account)
        .item(&counter)
        .separator()
        .item(&recent_header);
    for item in &recent_items {
        builder = builder.item(item);
    }
    let menu = builder
        .item(&delete_menu)
        .separator()
        .item(&toggle)
        .item(&settings)
        .separator()
        .item(&quit)
        .build()?;

    // Stash dynamic items so the watcher / toggle / recent list can update them.
    {
        let st = app.state::<AppState>();
        *st.counter_item.lock().unwrap() = Some(counter.clone());
        *st.toggle_item.lock().unwrap() = Some(toggle.clone());
        *st.recent_items.lock().unwrap() = recent_items;
        *st.delete_items.lock().unwrap() = delete_items;
        *st.delete_menu.lock().unwrap() = Some(delete_menu.clone());
        *st.account_item.lock().unwrap() = Some(account.clone());
    }

    let tray = TrayIconBuilder::with_id("main-tray")
        .icon(Image::from_bytes(TRAY_ICON_PNG)?)
        .icon_as_template(true)
        .tooltip("PixelVault")
        .menu(&menu)
        .on_menu_event(move |app, event| handle_menu(app, event.id().as_ref()))
        .build(app)?;

    *app.state::<AppState>().tray_icon.lock().unwrap() = Some(tray);

    // Reflect any persisted recent uploads into the freshly built menu.
    crate::refresh_recent(app);

    Ok(())
}

fn handle_menu(app: &AppHandle, id: &str) {
    match id {
        "toggle" => crate::toggle_watching(app),
        "settings" => {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
        "quit" => app.exit(0),
        _ if id.starts_with("recent-") && id != "recent-header" => {
            if let Ok(idx) = id["recent-".len()..].parse::<usize>() {
                copy_recent(app, idx);
            }
        }
        _ if id.starts_with("delete-") && id != "delete-menu" => {
            if let Ok(idx) = id["delete-".len()..].parse::<usize>() {
                crate::delete_recent(app, idx);
            }
        }
        _ => {}
    }
}

fn copy_recent(app: &AppHandle, idx: usize) {
    let recent = app.state::<AppState>().trial.recent_entries();
    if let Some((url, private)) = recent.get(idx) {
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            if clipboard.set_text(url.clone()).is_ok() {
                if *private {
                    // The signed URL is a bearer capability — keep it off the
                    // notification body (Notification Center history / lock
                    // screen), same as the upload path. It's on the clipboard.
                    crate::notify(app, "Private link copied", "Paste to share");
                } else {
                    crate::notify(app, "URL copied", url);
                }
            }
        }
    }
}
