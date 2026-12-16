//! Add tab's actions to the system menus, preserving the platform's standard
//! Edit, Services, Window and full-screen actions.
use tauri::menu::{MenuItem, PredefinedMenuItem};
use tauri::{App, Emitter};

pub fn install(app: &App) -> tauri::Result<()> {
    let Some(menu) = app.menu() else {
        return Ok(());
    };
    let action = |id: &str, label: &str, key: &str| {
        MenuItem::with_id(app, format!("tab-{id}"), label, true, Some(key))
    };
    let separator = || PredefinedMenuItem::separator(app);
    for (index, item) in menu.items()?.iter().enumerate() {
        let Some(submenu) = item.as_submenu() else {
            continue;
        };
        match submenu.text()?.as_str() {
            // The first submenu on macOS is the application menu.
            _ if index == 0 => submenu.insert_items(
                &[&action("settings", "Settings…", "Cmd+,")?, &separator()?],
                2,
            )?,
            "File" => {
                submenu.insert_items(&[&action("new", "New Chat", "Cmd+N")?, &separator()?], 0)?
            }
            "View" => submenu.insert_items(
                &[
                    &action("palette", "Command Palette…", "Cmd+Shift+P")?,
                    &action("sidebar", "Toggle Sidebar", "Cmd+/")?,
                    &separator()?,
                    &action("work", "Work", "Cmd+1")?,
                    &action("projects", "Projects", "Cmd+2")?,
                    &action("connections", "Connections", "Cmd+4")?,
                    &action("workflows", "Workflows", "Cmd+5")?,
                    &separator()?,
                ],
                0,
            )?,
            _ => {}
        }
    }
    app.on_menu_event(|handle, event| {
        if let Some(id) = event.id().as_ref().strip_prefix("tab-") {
            let _ = handle.emit_to("main", "tab://menu", id);
        }
    });
    Ok(())
}
