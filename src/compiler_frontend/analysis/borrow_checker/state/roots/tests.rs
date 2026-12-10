use super::{RootBits, RootSet};

#[test]
fn wide_root_routes_remain_sparse_and_fold_back_after_narrowing() {
    let width = 8192;
    let mut route = RootSet::empty(width);
    route.insert(width - 1);
    assert!(matches!(route.bits, RootBits::One(8191)));
    let mut other = RootSet::empty(width);
    other.insert(63);
    assert!(route.union_with(&other));
    assert!(matches!(&route.bits, RootBits::Sparse(roots) if roots.as_slice() == [63, 8191]));
    let mut dense = RootSet::full(width);
    assert!(dense.intersect_with(&route));
    assert_eq!(dense, route);
    assert!(matches!(&dense.bits, RootBits::Sparse(roots) if roots.len() == 2));
    let mut complement = RootSet::full(width);
    complement.subtract_with(&route);
    let mut dense_difference = RootSet::full(width);
    dense_difference.subtract_with(&complement);
    assert_eq!(dense_difference, route);
    assert!(matches!(&dense_difference.bits, RootBits::Sparse(roots) if roots.len() == 2));
    dense.subtract_with(&other);
    assert!(matches!(dense.bits, RootBits::One(8191)));
}
