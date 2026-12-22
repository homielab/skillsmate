//! Turns SKILL.md bodies into a flat list of display blocks the UI can render
//! with plain text widgets: headings, paragraphs, list items, code, quotes and
//! tables.
//! Inline formatting is flattened to text; links keep their label. HTML is
//! shown as text, never interpreted.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::sanitize::sanitize_display;

/// The most blocks kept of one document. A table counts one per row, so
/// many tables can't add up to more than this many rows.
const MAX_BLOCKS: usize = 400;
/// The most rows kept of one table, the header included.
const MAX_TABLE_ROWS: usize = 200;
/// The most columns kept of a table.
pub const MAX_TABLE_COLUMNS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Heading1,
    Heading2,
    Heading3,
    Paragraph,
    /// A list item; `depth` is its nesting level (0 = top).
    Bullet,
    Code,
    Quote,
    /// A table; its cells are in `rows`, the header row first.
    Table,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
    pub depth: usize,
    /// The rows of a table, each with as many cells as the header.
    pub rows: Vec<Vec<String>>,
    /// The rows and columns of a table that were left out of `rows`.
    pub cut_rows: usize,
    pub cut_columns: usize,
}

pub fn blocks(markdown: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut text = String::new();
    let mut kind: Option<BlockKind> = None;
    let mut list_depth = 0usize;
    let mut quote = false;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    // Of the table being read: its header's cells, the cells of the current
    // row, and the rows left out.
    let (mut columns, mut cells, mut cut_rows) = (0usize, 0usize, 0usize);
    // Blocks and table rows kept so far, against `MAX_BLOCKS`.
    let mut spent = 0usize;

    let flush = |out: &mut Vec<Block>,
                 spent: &mut usize,
                 text: &mut String,
                 kind: BlockKind,
                 depth: usize| {
        let t = if kind == BlockKind::Code {
            // Keep line breaks in code, but strip other control characters.
            text.trim_end()
                .lines()
                .map(sanitize_display)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            sanitize_display(text)
        };
        if !t.is_empty() && *spent < MAX_BLOCKS {
            *spent += 1;
            out.push(Block {
                kind,
                text: t,
                depth,
                rows: Vec::new(),
                cut_rows: 0,
                cut_columns: 0,
            });
        }
        text.clear();
    };

    for event in Parser::new_ext(markdown, Options::ENABLE_TABLES) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                kind = Some(match level {
                    HeadingLevel::H1 => BlockKind::Heading1,
                    HeadingLevel::H2 => BlockKind::Heading2,
                    _ => BlockKind::Heading3,
                });
            }
            Event::Start(Tag::Paragraph) => {
                if kind.is_none() {
                    kind = Some(if quote {
                        BlockKind::Quote
                    } else {
                        BlockKind::Paragraph
                    });
                }
            }
            Event::Start(Tag::List(_)) => {
                if let Some(k) = kind.take() {
                    flush(
                        &mut out,
                        &mut spent,
                        &mut text,
                        k,
                        list_depth.saturating_sub(1),
                    );
                }
                list_depth += 1;
            }
            Event::End(TagEnd::List(_)) => list_depth = list_depth.saturating_sub(1),
            Event::Start(Tag::Item) => kind = Some(BlockKind::Bullet),
            Event::Start(Tag::BlockQuote(_)) => quote = true,
            Event::End(TagEnd::BlockQuote(_)) => quote = false,
            Event::Start(Tag::CodeBlock(_)) => kind = Some(BlockKind::Code),
            Event::Start(Tag::Table(_)) => {
                if let Some(k) = kind.take() {
                    flush(
                        &mut out,
                        &mut spent,
                        &mut text,
                        k,
                        list_depth.saturating_sub(1),
                    );
                }
            }
            Event::End(TagEnd::TableCell) => {
                cells += 1;
                if row.len() < MAX_TABLE_COLUMNS {
                    row.push(sanitize_display(&text));
                }
                text.clear();
            }
            Event::End(TagEnd::TableHead) => {
                columns = std::mem::take(&mut cells);
                if spent < MAX_BLOCKS {
                    spent += 1;
                    rows.push(std::mem::take(&mut row));
                }
                row.clear();
            }
            Event::End(TagEnd::TableRow) => {
                cells = 0;
                // Without its header a table isn't shown at all.
                if !rows.is_empty() && rows.len() < MAX_TABLE_ROWS && spent < MAX_BLOCKS {
                    spent += 1;
                    rows.push(std::mem::take(&mut row));
                } else {
                    cut_rows += 1;
                }
                row.clear();
            }
            Event::End(TagEnd::Table) => {
                let mut rows = std::mem::take(&mut rows);
                let kept = rows.first().map_or(0, Vec::len);
                for r in &mut rows {
                    r.resize(kept, String::new());
                }
                if kept > 0 {
                    out.push(Block {
                        kind: BlockKind::Table,
                        text: String::new(),
                        depth: list_depth.saturating_sub(1),
                        rows,
                        cut_rows,
                        cut_columns: columns.saturating_sub(kept),
                    });
                }
                (columns, cut_rows) = (0, 0);
            }
            Event::End(
                TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item | TagEnd::CodeBlock,
            ) => {
                if let Some(k) = kind {
                    // A paragraph inside a list item belongs to the item.
                    if k == BlockKind::Bullet && matches!(event, Event::End(TagEnd::Paragraph)) {
                        continue;
                    }
                    flush(
                        &mut out,
                        &mut spent,
                        &mut text,
                        k,
                        list_depth.saturating_sub(1),
                    );
                    kind = None;
                }
            }
            Event::Text(t) | Event::Code(t) => text.push_str(&t),
            Event::Html(t) | Event::InlineHtml(t) => text.push_str(&t),
            Event::SoftBreak => text.push(' '),
            Event::HardBreak => text.push('\n'),
            _ => {}
        }
    }
    if let Some(k) = kind {
        flush(
            &mut out,
            &mut spent,
            &mut text,
            k,
            list_depth.saturating_sub(1),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_common_markdown() {
        let md = "# Title\n\nSome **bold** and [a link](http://x).\n\n## Steps\n\n- one\n- two\n  - nested\n\n```sh\nls -la\necho hi\n```\n\n> note\n";
        let b = blocks(md);
        let kinds: Vec<BlockKind> = b.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            vec![
                BlockKind::Heading1,
                BlockKind::Paragraph,
                BlockKind::Heading2,
                BlockKind::Bullet,
                BlockKind::Bullet,
                BlockKind::Bullet,
                BlockKind::Code,
                BlockKind::Quote,
            ]
        );
        assert_eq!(b[1].text, "Some bold and a link.");
        assert_eq!(b[5].text, "nested");
        assert_eq!(b[5].depth, 1);
        assert_eq!(b[6].text, "ls -la\necho hi");
    }

    #[test]
    fn reads_a_table_as_rows_of_cells() {
        let md = "Before\n\n| Option | What it **does** |\n|---|---|\n| `a \\| b` | either [one](http://x) |\n| short |\n\nAfter\n";
        let b = blocks(md);
        let kinds: Vec<BlockKind> = b.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            vec![BlockKind::Paragraph, BlockKind::Table, BlockKind::Paragraph]
        );
        assert_eq!(
            b[1].rows,
            vec![
                vec!["Option", "What it does"],
                vec!["a | b", "either one"],
                vec!["short", ""],
            ]
        );
        assert_eq!(b[2].text, "After");
    }

    #[test]
    fn a_table_keeps_a_limited_number_of_columns_and_says_what_it_cut() {
        let columns = 5_000;
        let line = |cell: &str| format!("|{}\n", format!(" {cell} |").repeat(columns));
        let md = format!("{}{}{}{}", line("h"), line("---"), line("a"), line("b"));
        let b = blocks(&md);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].rows.len(), 3);
        assert!(b[0].rows.iter().all(|r| r.len() == MAX_TABLE_COLUMNS));
        assert_eq!(b[0].cut_columns, columns - MAX_TABLE_COLUMNS);
        assert_eq!(b[0].cut_rows, 0);

        let small = blocks("| a | b |\n|---|---|\n| c | d |\n");
        assert_eq!((small[0].cut_rows, small[0].cut_columns), (0, 0));
    }

    #[test]
    fn many_tables_share_the_limit_of_one_document() {
        // One long table: its own limit, and the rows left out are counted.
        let long = format!("| a | b |\n|---|---|\n{}", "| c | d |\n".repeat(1_000));
        let b = blocks(&long);
        assert_eq!(b[0].rows.len(), MAX_TABLE_ROWS);
        assert_eq!(b[0].cut_rows, 1_001 - MAX_TABLE_ROWS);

        // Many tables: together no more rows than the document has blocks.
        let table = format!("| a | b |\n|---|---|\n{}\n", "| c | d |\n".repeat(99));
        let b = blocks(&table.repeat(500));
        let rows: usize = b.iter().map(|t| t.rows.len()).sum();
        assert_eq!(rows, MAX_BLOCKS);
        assert_eq!(b.len(), MAX_BLOCKS / 100);
        assert!(b.iter().all(|t| t.cut_rows == 0));

        // The table the limit falls in says what it lost.
        let b = blocks(&format!("{}{table}", "text\n\n".repeat(MAX_BLOCKS - 10)));
        let last = b.last().expect("a table");
        assert_eq!(last.rows.len(), 10);
        assert_eq!(last.cut_rows, 90);
    }

    #[test]
    fn a_malformed_table_stays_a_paragraph() {
        // No delimiter row, and a delimiter row with the wrong column count.
        for md in ["| a | b |\n| c | d |\n", "| a | b |\n|---|\n| c | d |\n"] {
            let b = blocks(md);
            assert_eq!(b.len(), 1, "{md}");
            assert_eq!(b[0].kind, BlockKind::Paragraph, "{md}");
            assert!(b[0].text.contains("| a | b |"), "{md}");
        }
    }

    #[test]
    fn strips_control_characters() {
        let b = blocks("hello \u{1b}[31mred\u{202e}");
        assert_eq!(b[0].text, "hello [31mred");
    }
}
