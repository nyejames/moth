use super::super::super::BorrowState;
use super::super::identity::FieldKey;
use super::ResolvedPlace;

impl BorrowState {
    pub(in super::super::super::super) fn resolve_alloc_path(
        &self,
        local: usize,
        local_mutable: &[bool],
        keys: impl IntoIterator<Item = FieldKey>,
    ) -> ResolvedPlace {
        let mut result = self.resolve_place_path(local, local_mutable, keys);
        self.load_place_content(&mut result, local_mutable, false);
        result.content.expect("allocation path requests content")
    }
}
