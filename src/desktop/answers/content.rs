//! Parse a bounded Markdown subset for text-only presentation.
use gpui::{FontStyle, FontWeight, HighlightStyle, StyledText, rgb};
use markdown::{Constructs, ParseOptions, mdast::Node, to_mdast};
use std::ops::Range;

pub(super) const MAX_BYTES: usize = 64 * 1024;

pub(super) fn parse(source: &str) -> Option<Node> {
    if source.len() > MAX_BYTES
        || source.lines().take(1501).count() > 1500
        || source
            .lines()
            .any(|line| line.matches(['>', '[', '*', '_', '~']).count() > 256)
    {
        return None;
    }
    let options = ParseOptions {
        constructs: Constructs {
            gfm_table: true,
            gfm_task_list_item: true,
            gfm_strikethrough: true,
            html_flow: false,
            html_text: false,
            ..Default::default()
        },
        gfm_strikethrough_single_tilde: false,
        ..Default::default()
    };
    let root = to_mdast(source, &options).ok()?;
    fits(&root, 0, &mut 2048).then_some(root)
}

fn fits(node: &Node, depth: usize, remaining: &mut usize) -> bool {
    if *remaining == 0 || depth > 16 {
        return false;
    }
    *remaining -= 1;
    if let Node::Table(table) = node {
        let columns = table.align.len();
        if columns == 0
            || columns > 16
            || table
                .children
                .iter()
                .any(|r| r.children().is_none_or(|cells| cells.len() != columns))
        {
            return false;
        }
    }
    node.children()
        .is_none_or(|nodes| nodes.iter().all(|child| fits(child, depth + 1, remaining)))
}

#[derive(Default)]
struct Inline {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl Inline {
    // Inherit styles before visiting leaves so GPUI gets disjoint UTF-8 ranges.
    fn walk(&mut self, node: &Node, mut style: HighlightStyle) {
        let start = self.text.len();
        match node {
            Node::Strong(_) => style.font_weight = Some(FontWeight::SEMIBOLD),
            Node::Emphasis(_) => style.font_style = Some(FontStyle::Italic),
            Node::Delete(_) => style.strikethrough = Some(Default::default()),
            Node::InlineCode(_) => style.background_color = Some(rgb(0xeeeeee).into()),
            _ => {}
        }
        if let Some(children) = node.children() {
            for child in children {
                self.walk(child, style);
            }
            if let Node::Link(link) = node
                && self.text[start..] != link.url
            {
                self.text.push_str(" (");
                self.text.push_str(&link.url);
                self.text.push(')');
            }
            return;
        }
        match node {
            Node::Break(_) => self.text.push('\n'),
            Node::Image(image) => self.image(&image.alt),
            Node::ImageReference(image) => self.image(&image.alt),
            Node::Definition(def) => self
                .text
                .push_str(&format!("[{}]: {}", def.identifier, def.url)),
            _ => self.text.push_str(&node.to_string()),
        }
        if self.text.len() != start && style != HighlightStyle::default() {
            self.highlights.push((start..self.text.len(), style));
        }
    }

    fn image(&mut self, alt: &str) {
        self.text
            .push_str(if alt.is_empty() { "[图片]" } else { alt });
    }
}

pub(super) fn styled(node: &Node) -> StyledText {
    let mut line = Inline::default();
    line.walk(node, HighlightStyle::default());
    StyledText::new(line.text).with_highlights(line.highlights)
}

#[cfg(test)]
mod tests {
    use super::{Inline, MAX_BYTES, parse};

    #[test]
    fn external_content_stays_text_and_nested_styles_are_disjoint() {
        let root = parse("**中文 *强调* 和 `fn`** [资料](file:///tmp/a) ![图](https://example.invalid/a) <img src='x'>").unwrap();
        let mut line = Inline::default();
        line.walk(&root, Default::default());
        assert_eq!(
            line.text,
            "中文 强调 和 fn 资料 (file:///tmp/a) 图 <img src='x'>"
        );
        assert_eq!(line.highlights.len(), 4);
        let mut end = 0;
        for (range, _) in line.highlights {
            assert!(range.start >= end && line.text.get(range.clone()).is_some());
            end = range.end;
        }
    }

    #[test]
    fn oversized_or_excessively_nested_answers_fall_back() {
        assert!(parse(&"a".repeat(MAX_BYTES + 1)).is_none());
        assert!(parse(&format!("{}body", "> ".repeat(20))).is_none());
        assert!(parse(&"x\n".repeat(1501)).is_none());
        assert!(parse(&"- **a**\n".repeat(700)).is_none());
    }
}
