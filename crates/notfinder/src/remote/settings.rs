//! Settings › General › Connections (spec 24): the "Use my ~/.ssh
//! configuration" switch and the saved servers with Remove buttons.

use gpui::{div, prelude::*, px, AnyElement, App, SharedString};

use crate::settings::widgets::{card, destructive_button, note, row, switch};
use crate::theme::ActiveTheme;

pub fn card_element(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let use_config = crate::prefs::prefs(cx).connections.use_ssh_config;
    let mut rows = vec![row(
        "Use my ~/.ssh configuration",
        "On: connect with your SSH keys, agent, ~/.ssh/config aliases and known_hosts; \
         nothing is stored in NotFinder. Off: ignore ~/.ssh/config and offer only the \
         private key set for each server.",
        switch("settings-ssh-config", use_config, theme).on_click(move |_, _, cx| {
            crate::prefs::update(cx, |p| {
                p.connections.use_ssh_config = !use_config;
                p.connections.ssh_choice_made = true;
            })
        }),
        theme,
    )
    .into_any_element()];
    let servers = &super::store::servers(cx).servers;
    if servers.is_empty() {
        rows.push(
            div()
                .px(px(16.))
                .py(px(12.))
                .child(note(
                    "No saved servers. Add one from the sidebar's \"Connect to Server…\" by \
                     entering sftp://user@host or an SSH alias.",
                    theme,
                ))
                .into_any_element(),
        );
    }
    for server in servers {
        let identity = server.identity();
        let id = SharedString::from(format!("settings-remove-server-{identity}"));
        let remove = destructive_button(id, "Remove", theme).on_click(move |_, _, cx| {
            super::servers::remove(&identity, cx);
        });
        let mut description = server.url();
        if server.password_auth {
            description.push_str(" \u{b7} password in the Keychain");
        }
        if server.reconnect_on_launch {
            description.push_str(" \u{b7} reconnects on launch");
        }
        rows.push(
            row(
                server.display_name().to_string(),
                description,
                remove,
                theme,
            )
            .into_any_element(),
        );
    }
    card(
        "Connections",
        Some("SFTP servers \u{2014} browse remote hosts over SSH from the sidebar.".into()),
        rows,
        theme,
    )
    .into_any_element()
}
