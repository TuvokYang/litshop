//! Revision-checked typed note table operations. The original document and
//! stable block/source identities survive all successful and failed edits.
use super::notes::{BlockContent, NoteDocument, NoteOperation};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum TableEdit {
    SetHeader {
        column: usize,
        text: String,
    },
    SetCell {
        row: usize,
        column: usize,
        text: String,
    },
    InsertRow {
        at: usize,
        cells: Vec<String>,
    },
    DeleteRow {
        row: usize,
    },
    MoveRow {
        from: usize,
        to: usize,
    },
    InsertColumn {
        at: usize,
        header: String,
        cells: Vec<String>,
    },
    DeleteColumn {
        column: usize,
    },
    MoveColumn {
        from: usize,
        to: usize,
    },
}
impl NoteDocument {
    /// Edits are applied sequentially to one table. Move destinations are
    /// final zero-based indices; insert positions may equal current length.
    /// Invalid edits leave the complete note untouched.
    pub fn edit_table(
        &self,
        expected_revision: u64,
        block_id: Uuid,
        edits: &[TableEdit],
    ) -> Result<Self> {
        ensure!(expected_revision == self.revision, "note revision conflict");
        ensure!(
            !edits.is_empty() && edits.len() <= 1024,
            "empty/oversized table edit batch"
        );
        self.validate()?;
        let block = self
            .blocks
            .iter()
            .find(|b| b.id == block_id)
            .context("table block missing")?;
        let BlockContent::Table { headers, rows } = &block.content else {
            anyhow::bail!("block is not a table")
        };
        let mut headers = headers.clone();
        let mut rows = rows.clone();
        // Prevent cumulative allocation beyond note budget; avoid cloning
        // arbitrary unbounded operations prior to validation. The final
        // NoteDocument validation also enforces the serialized note limit.
        let mut added_bytes = 0usize;
        for edit in edits {
            let add = |text: &str, total: &mut usize| -> Result<()> {
                ensure!(text.len() <= 4 * 1024 * 1024, "cell content too large");
                *total = total
                    .checked_add(text.len())
                    .context("table edit size overflow")?;
                ensure!(*total <= 64 * 1024 * 1024, "table edit byte budget");
                Ok(())
            };
            match edit {
                TableEdit::SetHeader { column, text } => {
                    add(text, &mut added_bytes)?;
                    *headers
                        .get_mut(*column)
                        .context("header column outside table")? = text.clone();
                }
                TableEdit::SetCell { row, column, text } => {
                    add(text, &mut added_bytes)?;
                    *rows
                        .get_mut(*row)
                        .and_then(|r| r.get_mut(*column))
                        .context("cell outside table")? = text.clone();
                }
                TableEdit::InsertRow { at, cells } => {
                    ensure!(
                        *at <= rows.len() && cells.len() == headers.len() && rows.len() < 20_000,
                        "invalid row insertion"
                    );
                    for cell in cells {
                        add(cell, &mut added_bytes)?;
                    }
                    rows.insert(*at, cells.clone());
                }
                TableEdit::DeleteRow { row } => {
                    ensure!(*row < rows.len(), "row outside table");
                    rows.remove(*row);
                }
                TableEdit::MoveRow { from, to } => {
                    ensure!(*from < rows.len() && *to < rows.len(), "row outside table");
                    let row = rows.remove(*from);
                    rows.insert(*to, row);
                }
                TableEdit::InsertColumn { at, header, cells } => {
                    ensure!(
                        *at <= headers.len() && headers.len() < 128 && cells.len() == rows.len(),
                        "invalid column insertion"
                    );
                    add(header, &mut added_bytes)?;
                    for cell in cells {
                        add(cell, &mut added_bytes)?;
                    }
                    headers.insert(*at, header.clone());
                    for (row, cell) in rows.iter_mut().zip(cells) {
                        row.insert(*at, cell.clone());
                    }
                }
                TableEdit::DeleteColumn { column } => {
                    ensure!(
                        headers.len() > 1 && *column < headers.len(),
                        "cannot remove this column"
                    );
                    headers.remove(*column);
                    for row in &mut rows {
                        row.remove(*column);
                    }
                }
                TableEdit::MoveColumn { from, to } => {
                    ensure!(
                        *from < headers.len() && *to < headers.len(),
                        "column outside table"
                    );
                    let col = headers.remove(*from);
                    headers.insert(*to, col);
                    for row in &mut rows {
                        let cell = row.remove(*from);
                        row.insert(*to, cell);
                    }
                }
            }
        }
        self.apply(
            expected_revision,
            &[NoteOperation::Replace {
                id: block_id,
                content: BlockContent::Table { headers, rows },
            }],
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::{NoteBlock, SourceLink};
    #[test]
    fn table_edits_are_atomic_and_preserve_typed_note_references() {
        let mut note = NoteDocument::new("Data");
        let table = NoteBlock::new(BlockContent::Table {
            headers: vec!["x".into(), "y".into()],
            rows: vec![vec!["1".into(), "a".into()], vec!["2".into(), "b".into()]],
        });
        let id = table.id;
        note.blocks.push(table);
        note.blocks.push(NoteBlock::new(BlockContent::Formula {
            latex: r"\frac{x}{y}".into(),
        }));
        let source = SourceLink::new("unit-1", "Evidence");
        note.blocks
            .push(NoteBlock::new(BlockContent::Reference { source }));
        let next = note
            .edit_table(
                0,
                id,
                &[
                    TableEdit::InsertColumn {
                        at: 1,
                        header: "測定".into(),
                        cells: vec!["v1".into(), "v2".into()],
                    },
                    TableEdit::MoveRow { from: 1, to: 0 },
                    TableEdit::MoveColumn { from: 2, to: 0 },
                    TableEdit::SetCell {
                        row: 0,
                        column: 2,
                        text: "校訂".into(),
                    },
                    TableEdit::DeleteRow { row: 1 },
                    TableEdit::InsertRow {
                        at: 1,
                        cells: vec!["c".into(), "3".into(), "v3".into()],
                    },
                    TableEdit::DeleteColumn { column: 1 },
                    TableEdit::SetHeader {
                        column: 0,
                        text: "label".into(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(next.revision, 1);
        assert_eq!(next.blocks[0].id, id);
        assert_eq!(&next.blocks[1..], &note.blocks[1..]);
        assert_eq!(next.references(), note.references());
        assert_eq!(
            next.blocks[0].content,
            BlockContent::Table {
                headers: vec!["label".into(), "測定".into()],
                rows: vec![
                    vec!["b".into(), "校訂".into()],
                    vec!["c".into(), "v3".into()]
                ]
            }
        );
        assert_eq!(
            NoteDocument::from_json(&next.to_json().unwrap()).unwrap(),
            next
        );
        let md = next.to_markdown_lossless().unwrap();
        assert_eq!(NoteDocument::from_markdown_lossless(&md).unwrap(), next);
        assert!(next
            .edit_table(0, id, &[TableEdit::DeleteRow { row: 0 }])
            .is_err());
        assert!(next
            .edit_table(
                1,
                id,
                &[
                    TableEdit::SetCell {
                        row: 0,
                        column: 0,
                        text: "modified".into()
                    },
                    TableEdit::DeleteRow { row: 99 }
                ]
            )
            .is_err());
        assert_eq!(next.revision, 1);
        assert_eq!(note.revision, 0);
    }
}
