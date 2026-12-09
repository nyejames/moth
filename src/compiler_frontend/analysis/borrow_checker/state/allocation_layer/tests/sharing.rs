use super::super::super::BorrowState;
use super::super::identity::AllocId;
use super::SharingRow;
use super::ordered_pair;

impl BorrowState {
    pub(in super::super::super::super) fn relate_views(
        &mut self,
        a: AllocId,
        b: AllocId,
        may_share: bool,
    ) {
        let (a, b) = ordered_pair(a, b);
        self.layer.sharing.edit_row(
            &self.layer.table.borrow(),
            SharingRow::Pair(a, b),
            may_share,
            true,
        );
    }
}
