use crate::{
    decor::{self, Embed, Widget},
    state::State,
};
use rune::{Cx, El, Key, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, memo, row, text_input};
use rune_kit::Kit;
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    rc::Rc,
};

const GUTTER: f32 = 40.0;
const MAX_HEIGHTS: usize = 1024;

type Images = Rc<BTreeMap<String, rune::Image>>;

fn embed(s: &State, input: El, widget: &Widget, k: &Kit, width: f32, images: &Images) -> El {
    let range = widget.source.clone();
    if widget.kind == Embed::Rule {
        return input.line_widget(
            widget.at,
            decor::LINE,
            row()
                .key(format!("rule-{}", range.start))
                .w_full()
                .items_center()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    crate::press::edit_at(s, range.start, tx)
                })
                .child(el().w_full().h(1.0).fill(k.c.border_base)),
        );
    }
    let source = &s.edit.text[range.clone()];
    let mut hasher = DefaultHasher::new();
    (source, width.to_bits()).hash(&mut hasher);
    let id = hasher.finish();
    let child = col().child(
        col()
            .key(format!("embed-{}", range.start))
            .w_full()
            .min_w(0.0)
            .pb(8.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                crate::press::edit_block(s, range.clone(), tx)
            })
            .on_layout_tx(move |s: &mut State, rect, tx| {
                let known = s.embed_heights.get(&id);
                if known.is_none_or(|height| (height - rect[3]).abs() > 0.5) {
                    if s.embed_heights.len() >= MAX_HEIGHTS {
                        s.embed_heights.clear();
                    }
                    s.embed_heights.insert(id, rect[3]);
                    s.embed_revision += 1;
                } else {
                    tx.live_only();
                }
            })
            .child(crate::markdown::reading(
                source,
                k,
                width,
                s.current.clone().unwrap_or_default(),
                widget.source.clone(),
                images.clone(),
            )),
    );
    match s.embed_heights.get(&id) {
        Some(height) => input.line_widget(widget.at, *height, child),
        None => input.line_widget_auto(widget.at, child),
    }
}

fn press_link(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(at) = id.strip_prefix("task:") {
        if tx.press_point().is_none()
            && let Ok(at) = at.parse()
        {
            crate::tasks::toggle_at(s, at, tx);
        }
        return;
    }
    crate::live::blur(s);
    if let Some(start) = id.strip_prefix("copy:") {
        if let Some(code) = start
            .parse()
            .ok()
            .and_then(|start| decor::code(&s.edit.text, start))
        {
            tx.copy(code);
        }
    } else if let Some(tag) = id.strip_prefix("tag:") {
        crate::launcher::open_tag(s, tag);
    } else {
        crate::links::follow(s, id, tx);
    }
}

fn input_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    s.arrow_from = None;
    if s.edit.is_composing() {
        return false;
    }
    if ev.key == Key::Escape && s.dialog.is_none() {
        crate::live::blur(s);
        return true;
    }
    if crate::key(s, ev, tx) {
        return true;
    }
    if ev.key == Key::Enter && ev.mods == rune::Mods::default() {
        let near = s.near(s.edit.focus..s.edit.focus);
        crate::typing::insert_newline(&mut s.edit, near);
        crate::live::changed(s, tx);
        return true;
    }
    let shift = rune::Mods {
        shift: true,
        ..Default::default()
    };
    if ev.key == Key::Tab && (ev.mods == rune::Mods::default() || ev.mods == shift) {
        let handled = crate::typing::indent(&mut s.edit, ev.mods.shift);
        if handled {
            crate::live::changed(s, tx);
        }
        return handled;
    }
    if ev.mods == rune::Mods::default()
        && matches!(ev.key, Key::Up | Key::Down | Key::Left | Key::Right)
    {
        s.arrow_from = Some(s.edit.focus);
    }
    false
}

fn enter_embed(s: &mut State, _: &mut Tx) {
    let Some(from) = s.arrow_from.take() else {
        return;
    };
    let to = s.edit.focus;
    let near = s.near(from.min(to)..from.max(to));
    let start = near.start;
    if let Some(caret) = decor::cross_embed(&s.edit.text[near], from - start, to - start) {
        s.edit.set_caret(start + caret);
    }
}

fn document(s: &State, selection: Option<Range<usize>>, k: &Kit, width: f32, images: Images) -> El {
    let visible = s.visible.borrow();
    let parts = visible.parts(&s.edit);
    let look = decor::decorate(&s.edit.text, &parts, selection, width, k, &visible.outline);
    let mut input = text_input(&s.edit, TextStyle::new(decor::BODY, 400.0).lh(decor::LINE))
        .key("input")
        .label("Markdown note")
        .w_full()
        .min_w(0.0)
        .min_h(decor::LINE)
        .color(k.c.text_base)
        .caret(k.c.text_accent, k.selection())
        .placeholder("Let your thoughts take shape…", k.c.text_muted)
        .wrap_anywhere()
        .on_edit(|s: &mut State| &mut s.edit);
    for (at, height) in look.folds {
        input = input.line_widget(at, height, el().w_full().h(height));
    }
    for widget in &look.widgets {
        input = embed(s, input, widget, k, width, &images);
    }
    input = input
        .conceal(look.conceal)
        .replace_ranges(look.replace)
        .line_fills(look.fills)
        .line_layouts(look.layouts)
        .text_decorations(look.strikes)
        .decorations(look.spans)
        .text_highlights(crate::live::scroll_targets(&s.edit))
        .on_link(press_link)
        .on_pressing_change(crate::press::changed)
        .on_input_press(crate::press::started)
        .on_input_paste(crate::attachments::paste)
        .on_input_key(input_key)
        .on_input_selection(enter_embed)
        .on_input_change(crate::live::changed);
    if !s.edit.is_composing() {
        for link in look.links {
            input = input.link(link);
        }
    }
    col().w_full().min_w(0.0).child(input)
}

pub fn view(s: &State, k: &Kit, cx: &mut Cx<State>) -> El {
    let width = s.reading_width;
    s.visible.borrow_mut().sync(&s.edit.text, width);
    let place = s.press.borrow_mut().show(&s.edit);
    let images: Images = Rc::new(
        s.workspace
            .as_deref()
            .zip(s.current.as_deref())
            .map_or_else(Default::default, |(root, note)| {
                s.attachment_preview
                    .images(root, note, &s.visible.borrow().outline.image_source())
            }),
    );
    s.visible.borrow_mut().images_ready = images.values().all(|image| image.size().is_some());
    let version = (
        (
            s.visible.borrow().outline.revision,
            s.visible.borrow().revision,
            &s.workspace,
            &s.current,
        ),
        (s.edit.anchor, s.edit.focus, s.edit.focused, place),
        s.edit
            .secondary_carets()
            .map(|(anchor, focus, _)| (anchor, focus))
            .collect::<Vec<_>>(),
        s.edit
            .preedit()
            .map(|(text, cursor)| (text.to_owned(), cursor)),
        (s.theme, cx.system_dark()),
        (width.to_bits(), s.embed_revision),
        images
            .iter()
            .map(|(url, image)| (url.clone(), image.id(), image.size().is_some()))
            .collect::<Vec<_>>(),
    );
    let document = memo("document", version, || {
        document(s, place.selection(), k, width, images)
    });
    let content = row().w_full().px(GUTTER).py(32.0).child(
        col()
            .w_full()
            .min_w(0.0)
            .instant_changes()
            .on_layout_tx(|s: &mut State, rect, tx| {
                if (s.reading_width - rect[2]).abs() > 0.5 {
                    s.reading_width = rect[2].max(1.0);
                    crate::visible::schedule(s, tx);
                } else {
                    tx.live_only();
                }
            })
            .child(document),
    );
    let viewport = col()
        .key("editor-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(k.c.page)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(24.0)
        .on_scroll_offset_state(crate::visible::scrolled)
        .on_layout_tx(|s: &mut State, rect, tx| {
            s.press.get_mut().top = rect[1];
            tx.live_only();
        })
        .on_press(|s: &mut State, tx: &mut Tx| {
            if s.dialog.is_none() {
                crate::live::focus(s);
                tx.focus("input", false);
            }
        })
        .role("group")
        .label("Live Markdown document")
        .child(content);
    s.navigation.watch_scroll(viewport)
}
