//! Inline @, / and $ completion. Keep the original text editable, including
//! while switching projects and restoring drafts.
use super::*;
use agent_one::directives::{MODES, token};
use gpui_component::input::RopeExt;

#[derive(Default)]
pub(super) struct Completion {
    selected: usize,
    dismissed: bool,
}
struct Entry {
    insert: String,
    description: String,
}
struct Menu {
    from: usize,
    to: usize,
    title: &'static str,
    entries: Vec<Entry>,
}

fn marker_at(text: &str, cursor: usize) -> Option<(usize, char, &str)> {
    let before = text.get(..cursor)?;
    let start = before
        .char_indices()
        .rev()
        .find(|(_, v)| v.is_whitespace())
        .map(|(i, v)| i + v.len_utf8())
        .unwrap_or(0);
    let word = &before[start..];
    let ch = word.chars().next()?;
    if !matches!(ch, '@' | '/' | '$') || word[1..].contains(['/', '\\']) {
        return None;
    }
    Some((start, ch, &word[1..]))
}

impl Desk {
    fn suggestions(&self, cx: &App) -> Option<Menu> {
        if self.view != Page::Chat || self.pending_choice.is_some() || self.completion.dismissed {
            return None;
        }
        let input = self.composer.read(cx);
        let text = input.value();
        let cursor = input.cursor();
        let (from, ch, query) = marker_at(&text, cursor)?;
        let q = query.to_lowercase();
        let mut entries = vec![];
        let mut add = |name: &str, info: &str| {
            if name.to_lowercase().contains(&q) || info.to_lowercase().contains(&q) {
                entries.push(Entry {
                    insert: token(ch, name),
                    description: info.to_owned(),
                })
            }
        };
        let title = match ch {
            '@' => {
                for b in &self.state.bots {
                    add(&b.name, &b.instructions)
                }
                "唤醒 Bot"
            }
            '/' => {
                if from == 0 {
                    add("team", "团队协作 · 输入目标，自动分工和汇总");
                }
                for (name, info) in MODES {
                    add(name, info)
                }
                "选择模式"
            }
            '$' => {
                for s in &self.state.skills {
                    if s.enabled {
                        add(&s.name, &s.summary)
                    }
                }
                "调用技能"
            }
            _ => return None,
        };
        if entries.is_empty() && !q.is_empty() {
            return None;
        }
        let to = cursor
            + text[cursor..]
                .find(|v: char| !v.is_alphanumeric() && v != '-' && v != '_')
                .unwrap_or(text.len() - cursor);
        Some(Menu {
            from,
            to,
            title,
            entries,
        })
    }

    fn replace_token(
        &mut self,
        from: usize,
        to: usize,
        insert: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.update(cx, |v, cx| {
            let mut text = v.value().to_string();
            if text.get(from..to).is_none() {
                return;
            }
            let replacement = format!("{insert} ");
            text.replace_range(from..to, &replacement);
            v.set_value(text, w, cx);
            let pos = v.text().offset_to_position(from + replacement.len());
            v.set_cursor_position(pos, w, cx);
        });
        self.completion = Completion::default();
        cx.notify();
    }
    pub(super) fn insert_bot(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.replace_token(0, 0, &token('@', &self.state.bots[i].name), w, cx);
    }
    // InputState consumes Enter, Tab and arrows as actions before key-down
    // listeners run. Intercept only while this window's composer owns focus.
    pub(super) fn completion_keys(w: &Window, cx: &mut Context<Self>) -> Subscription {
        let window = w.window_handle();
        let desk = cx.weak_entity();
        cx.intercept_keystrokes(move |event, w, cx| {
            let k = &event.keystroke;
            if window == w.window_handle()
                && k.modifiers == Modifiers::default()
                && matches!(k.key.as_str(), "up" | "down" | "enter" | "tab" | "escape")
            {
                let _ = desk.update(cx, |s, cx| s.complete_key(k, w, cx));
            }
        })
    }
    fn complete_key(&mut self, k: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composer.read(cx).focus_handle(cx).is_focused(w) {
            return;
        }
        let Some(menu) = self.suggestions(cx) else {
            return;
        };
        let count = menu.entries.len();
        let at = self.completion.selected.min(count.saturating_sub(1));
        match k.key.as_str() {
            "escape" => self.completion.dismissed = true,
            "up" if count > 0 => self.completion.selected = (at + count - 1) % count,
            "down" if count > 0 => self.completion.selected = (at + 1) % count,
            "enter" | "tab" if count > 0 => {
                self.replace_token(menu.from, menu.to, &menu.entries[at].insert, w, cx)
            }
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
    }
    pub(super) fn completion_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let menu = self.suggestions(cx)?;
        let n = menu.entries.len();
        let selected = self.completion.selected.min(n.saturating_sub(1));
        let start = selected.saturating_sub(3);
        let mut popup = col()
            .debug_selector(|| "command-menu".into())
            .absolute()
            .bottom(relative(1.))
            .left(px(0.))
            .mb_2()
            .w_full()
            .max_w(px(426.))
            .rounded(px(14.))
            .bg(rgb(WHITE))
            .border_1()
            .border_color(rgb(RULE))
            .shadow_md()
            .p(px(6.))
            .text_size(px(13.))
            .occlude()
            .child(
                row()
                    .h(px(27.))
                    .px_2()
                    .child(label(menu.title))
                    .child(gap())
                    .child(label(if n > 4 {
                        format!("{} / {n}   ↑ ↓", selected + 1)
                    } else {
                        "↑ ↓   Enter".into()
                    })),
            );
        if n == 0 {
            popup = popup.child(label("没有已启用的技能").p_2())
        }
        for (i, item) in menu.entries.into_iter().enumerate().skip(start).take(4) {
            let title = item.insert.clone();
            popup = popup.child(
                btn(
                    format!("match-{i}"),
                    title,
                    None,
                    i == selected,
                    cx,
                    move |s, w, cx| s.replace_token(menu.from, menu.to, &item.insert, w, cx),
                )
                .w_full()
                .child(label(item.description).truncate().min_w_0().flex_1()),
            );
        }
        Some(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::marker_at;
    #[test]
    fn utf8_and_partial_commands() {
        let text = "说明 @研 示例";
        let at = "说明 @研".len();
        assert_eq!(marker_at(text, at), Some(("说明 ".len(), '@', "研")));
        assert_eq!(marker_at("a@b", 3), None);
        assert_eq!(marker_at("/usr/bin", 8), None);
        assert_eq!(marker_at("$meet", 5), Some((0, '$', "meet")));
    }
}
