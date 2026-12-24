//! Native answer layout. Model output never becomes an image, browser or command.
mod content;

use super::*;
use content::styled;
use markdown::mdast::{Code, List, Node, Table};

#[derive(Default)]
pub(super) struct Cache {
    thread: Option<usize>,
    entries: std::collections::HashMap<(usize, usize), (String, Option<Node>)>,
    pub(super) expanded: Vec<String>,
}

impl Cache {
    pub(super) fn select(&mut self, thread: Option<usize>) {
        if self.thread != thread {
            self.entries.clear();
            self.expanded.clear();
            self.thread = thread;
        }
    }

    pub(super) fn render(
        &mut self,
        turn: usize,
        part: usize,
        source: &str,
        t: &Turn,
        cx: &Context<Desk>,
    ) -> Div {
        let source = source.trim_end();
        let plain = || div().w_full().whitespace_normal().child(source.to_owned());
        if t.status == "执行中" || t.answer.len() > content::MAX_BYTES {
            return plain();
        }
        let (saved, parsed) = self.entries.entry((turn, part)).or_default();
        if saved != source {
            *parsed = content::parse(source);
            source.clone_into(saved);
        }
        let Some(Node::Root(root)) = parsed else {
            return plain();
        };
        Layout {
            cx,
            turn: if part == 0 {
                turn.to_string()
            } else {
                format!("{turn}-{part}")
            },
            code: 0,
            table: 0,
        }
        .blocks(&root.children)
    }
}

struct Layout<'a, 'b> {
    cx: &'a Context<'b, Desk>,
    turn: String,
    code: usize,
    table: usize,
}

impl Layout<'_, '_> {
    fn blocks(&mut self, nodes: &[Node]) -> Div {
        col()
            .w_full()
            .min_w_0()
            .gap(px(10.))
            .whitespace_normal()
            .children(nodes.iter().map(|node| {
                match node {
                    Node::Heading(h) => div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(match h.depth {
                            1 => 21.,
                            2 => 18.,
                            _ => 16.,
                        }))
                        .line_height(px(28.))
                        .child(styled(node)),
                    Node::Blockquote(q) => div()
                        .border_l_2()
                        .border_color(rgb(0xd0d0d0))
                        .pl(px(14.))
                        .text_color(rgb(0x555555))
                        .child(self.blocks(&q.children)),
                    Node::ThematicBreak(_) => div().w_full().h(px(1.)).bg(rgb(RULE)),
                    Node::List(list) => self.list(list),
                    Node::Code(code) => self.code(code),
                    Node::Table(table) => self.table(table),
                    _ => div().w_full().child(styled(node)),
                }
            }))
    }

    fn list(&mut self, list: &List) -> Div {
        col()
            .gap_1()
            .children(list.children.iter().enumerate().map(|(n, node)| {
                let Node::ListItem(item) = node else {
                    return div().child(styled(node));
                };
                let prefix = match item.checked {
                    Some(true) => "☑".into(),
                    Some(false) => "☐".into(),
                    None if list.ordered => format!("{}.", list.start.unwrap_or(1) as usize + n),
                    None => "•".into(),
                };
                row()
                    .items_start()
                    .gap_2()
                    .child(div().min_w(px(15.)).child(prefix))
                    .child(div().min_w_0().flex_1().child(self.blocks(&item.children)))
            }))
    }

    fn code(&mut self, code: &Code) -> Div {
        let id = format!("{}-{}", self.turn, self.code);
        self.code += 1;
        let value = SharedString::from(code.value.clone());
        let copy = value.clone();
        col()
            .w_full()
            .min_w_0()
            .bg(rgb(0xf7f7f7))
            .rounded(px(12.))
            .overflow_hidden()
            .child(
                row()
                    .px_3()
                    .gap_2()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(
                        label(code.lang.clone().unwrap_or_else(|| "代码".into()))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        btn(
                            format!("copy-code-{id}"),
                            "复制代码",
                            Some(I::Copy),
                            false,
                            self.cx,
                            move |s, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                                s.notice = "已复制代码".into();
                            },
                        )
                        .h(px(30.)),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("code-{id}")))
                    .w_full()
                    .overflow_x_scroll()
                    .px_4()
                    .pt_1()
                    .pb_3()
                    .whitespace_nowrap()
                    .font_family(if cfg!(target_os = "macos") {
                        "Menlo"
                    } else {
                        "Consolas"
                    })
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .child(value),
            )
    }

    fn table(&mut self, table: &Table) -> Div {
        let id = format!("table-{}-{}", self.turn, self.table);
        self.table += 1;
        let rows = table.children.iter().enumerate().map(|(index, r)| {
            row()
                .w_full()
                .items_start()
                .when(index == 0, |d| {
                    d.bg(rgb(FAINT)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(index != 0, |d| d.border_t_1().border_color(rgb(RULE)))
                .children(
                    r.children()
                        .into_iter()
                        .flatten()
                        .map(|cell| div().min_w_0().flex_1().px_3().py_2().child(styled(cell))),
                )
        });
        div()
            .debug_selector(|| "answer-table".into())
            .w_full()
            .min_w_0()
            .text_size(px(14.))
            .line_height(px(22.))
            .border_1()
            .border_color(rgb(RULE))
            .rounded(px(10.))
            .overflow_hidden()
            .child(
                div().id(SharedString::from(id)).overflow_x_scroll().child(
                    col()
                        .w_full()
                        .min_w(px(132. * table.align.len() as f32))
                        .children(rows),
                ),
            )
    }
}
