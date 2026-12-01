use super::super::super::BorrowState;
use super::{AllocBase, AllocId, AllocKey, RecurringBlocks};
use crate::compiler_frontend::hir::ids::BlockId;
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;
use std::rc::Rc;

impl BorrowState {
    pub(in super::super::super::super) fn shares_test_recurring_index(
        &self,
        index: &Rc<FxHashSet<BlockId>>,
    ) -> bool {
        matches!(&self.layer.table.borrow().cyclic_blocks,
            Some(RecurringBlocks::Shared(blocks)) if Rc::ptr_eq(blocks, index))
    }

    pub(in super::super::super::super) fn canonical_test_allocations(
        &self,
        vocabulary: &mut BTreeMap<String, AllocId>,
    ) -> impl Fn(AllocId) -> AllocId + use<> {
        let table = self.layer.table.borrow();
        let mut keys = Vec::<String>::with_capacity(table.infos.len());
        let mut ids = Vec::with_capacity(table.infos.len());
        for info in &table.infos {
            let key_of = |id: AllocId| {
                if id == AllocId::EMPTY {
                    "<empty>"
                } else {
                    keys[id.0 as usize].as_str()
                }
            };
            let name = match info.key {
                AllocKey::Base(AllocBase::RoutedCall(backing, root)) => {
                    format!(
                        "route({},{})",
                        key_of(backing),
                        table.call_routes[&backing].test_name(root)
                    )
                }
                AllocKey::Base(base) => format!("{base:?}"),
                AllocKey::Child(parent, selector) => {
                    format!("child({},{selector:?})", key_of(parent))
                }
                AllocKey::Copied(graph, source) => {
                    format!("copy({},{})", key_of(graph), key_of(source))
                }
                AllocKey::CopiedOccurrence(graph, source) => {
                    format!("occurrence({},{})", key_of(graph), key_of(source))
                }
                AllocKey::CopyPair(graph, a, b) => {
                    let (a, b) = (key_of(a), key_of(b));
                    format!("pair({},{},{})", key_of(graph), a.min(b), a.max(b))
                }
            };
            let next = AllocId(vocabulary.len() as u32);
            ids.push(*vocabulary.entry(name.clone()).or_insert(next));
            keys.push(name);
        }
        move |id| {
            if id == AllocId::EMPTY {
                id
            } else {
                ids[id.0 as usize]
            }
        }
    }
}
