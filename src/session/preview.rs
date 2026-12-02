use crate::check::lower::{
    restore_table, truncate_tables, Index, Journal, Undo,
};
use crate::meter::RunBound;
use crate::value::copy::{tables::TableCopy, Copier};

pub(super) fn admission_preview(
    index: &Index,
    journal: &Journal,
    copier: &Copier,
) -> Result<TableCopy, RunBound> {
    let mut preview = TableCopy(copier.tables(&index.tables())?);
    for undo in journal.undos.iter().rev() {
        copier.meter.work(1)?;
        let undo = match undo {
            Undo::Meaning(index, meaning) => {
                Some(Undo::Meaning(*index, copier.meaning(meaning)?))
            }
            Undo::SessionMeaning(slot, value) => Some(Undo::SessionMeaning(
                *slot,
                value.as_ref().map(|ty| copier.ty(ty)).transpose()?,
            )),
            Undo::SlotEntry(index, slot) => {
                Some(Undo::SlotEntry(*index, copier.slot(slot)?))
            }
            Undo::Node(index, node) => {
                Some(Undo::Node(*index, copier.node(node)?))
            }
            Undo::Rows(index, rows) => Some(Undo::Rows(*index, *rows)),
            Undo::Slot(..)
            | Undo::Shape(..)
            | Undo::Visible(..)
            | Undo::SourceModule(..) => None,
        };
        if let Some(undo) = undo {
            if restore_table(&mut preview.0, undo).is_some() {
                unreachable!("a planned table restoration");
            }
        }
    }
    truncate_tables(&mut preview.0, &journal.mark);
    Ok(preview)
}
