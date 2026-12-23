mod banners;
mod dialog;
mod note;
mod sidebar;
pub(super) use note::editor;

use self::banners::{conflict_banner, recovery_prompt, sync_conflict_banner, visible_error};
use self::note::{empty, header, status};
use self::sidebar::sidebar;
use super::{key, state::State};
use rune::{Cx, El, Icon, ScrollSpec, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant};

const GUTTER: f32 = 28.0;
static LOGO: Icon = Icon {
    name: "munin-raven",
    view: 1254.0,
    body: include_str!("../../assets/munin-logo.svg"),
};
static PANEL: Icon = Icon {
    name: "munin-panel",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M9 4v16" stroke="currentColor" stroke-width="1.5"/>"#,
};
static PLUS: Icon = Icon {
    name: "munin-plus",
    view: 24.0,
    body: r#"<path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
static RENAME: Icon = Icon {
    name: "munin-rename",
    view: 24.0,
    body: r#"<path d="m15 4 5 5-11 11H4v-5L15 4Zm-2 2 5 5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#,
};
static TRASH: Icon = Icon {
    name: "munin-trash",
    view: 24.0,
    body: r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn action(glyph: &'static Icon, label: &str) -> IconButton {
    IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Large)
        .help(label)
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = crate::theme::kit(s.theme, cx.system_dark());
    if s.recovery.pending.is_some() {
        return recovery_prompt(s, &k);
    }
    let chrome = cx.chrome_insets();
    let leading = cx.titlebar_inset().max(chrome.leading);
    if s.settings {
        return super::launcher::mount(
            s,
            &k,
            rune_kit::root(
                super::settings::view(s, &k, leading, chrome.trailing),
                Vec::new(),
            )
            .on_key(key),
        );
    }
    let controls_height = if leading > 0.0 {
        chrome.height.max(40.0)
    } else {
        0.0
    };
    let mut pane = col()
        .key("writing-surface")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .fill(k.c.page)
        .child(header(s, &k, leading, chrome.trailing));
    if !s.sync.conflicts().is_empty() {
        pane = pane.child(sync_conflict_banner(s, &k));
    }
    if s.recovery.conflict {
        pane = pane.child(conflict_banner(s, &k));
    }
    if let Some(error) = visible_error(s).or(s.recovery.warning.as_ref()) {
        pane = pane.child(
            col()
                .key("error-banner")
                .w_full()
                .max_h(100.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(GUTTER)
                .py(12.0)
                .fill(k.c.danger.bg)
                .child(
                    text(error.clone())
                        .w_full()
                        .wrap_anywhere()
                        .font(k.ty.ui)
                        .color(k.c.danger.fg),
                ),
        );
    }
    if let Some(mode) = s.dialog {
        pane = pane.child(dialog::dialog(s, mode, &k));
    }
    pane = if s.history.is_some() {
        pane.child(super::history_ui::view(s, &k))
    } else if s.current.is_some() {
        pane.child(super::live::view(s, &k, cx))
            .child(status(s, &k))
    } else {
        pane.child(empty(s, &k))
    };
    let mut body =
        row()
            .w_full()
            .h_full()
            .fill(k.c.page)
            .on_layout_tx(|s: &mut State, rect, tx| {
                let size = (rect[2], rect[3]);
                if s.viewport != size {
                    s.viewport = size;
                } else {
                    tx.live_only();
                }
            });
    if s.sidebar {
        body = body.child(sidebar(s, &k, controls_height));
    }
    let base = super::context::menu(s, &k, body.on_key(key).child(pane));
    super::launcher::mount(s, &k, base).on_paste_content(|s, content, tx| {
        crate::attachments::paste(s, content, tx);
    })
}
