use super::index::AuthoredEvidence;
use super::test_support::{
    ResultFixture, build_sparse_index_for_test, entry_value_port, named_function,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, Coverage, EntryPort, ExportPort, FamilyPort, FamilyPost,
    ObjectRef, Occurrence, OpaqueClause, OpaqueDestination, OpaqueSources, OutputPort, PathAccess,
    Permission, PermissionRequirement, PermissionTarget, PortId, Post, ReachBound, ReachKind,
    ReceiverDependency, RetainedRoute, ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef,
    ValueSource,
    declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
    guard::{Guard, Predicate, ProjectionCongruence, Role},
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallField, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fmt::Write as _;
use std::sync::Arc;

const FIRST: CallField = CallField::Field(0);
const SECOND: CallField = CallField::Field(1);

type Path = (usize, &'static [CallField]);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CellStrength {
    Replace,
    WeakJoin,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FamilyStrength {
    Extend,
    ReplaceAll,
}

// A source donor supplies real authored HIR evidence. Some valid individual
// ABI effects cannot be spelled in Moth; their fixtures supply a full post.
fn imported(
    source: &str,
    relay: &str,
    source_authored: bool,
    amend: impl FnOnce(
        &mut PublicCallSummary,
        &mut AllocationDeclaration,
        &mut TypedCallAllocationFacts,
    ),
) -> ResultFixture {
    let fixture = AuthoredImportFixture::new(source);
    let mut checker = ResultFixture::checker_for(&fixture.donor);
    let indexes = build_sparse_index_for_test(&mut checker).unwrap();
    let function = named_function(&checker, "effect");
    let index = &indexes[&function.id];
    let mut summary = checker.public_call_summaries[&function.id].clone();
    let (mut proof, mut facts) = if source_authored {
        (
            (**index.authored.declaration().expect("donor has a HIR proof")).clone(),
            index
                .evaluate_canonical(&checker, function)
                .expect("donor HIR replay"),
        )
    } else {
        (
            AllocationDeclaration::default(),
            TypedCallAllocationFacts::default(),
        )
    };
    amend(&mut summary, &mut proof, &mut facts);
    summary.allocation_declaration = Some(Arc::new(proof));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(facts));
    ResultFixture(fixture.lower_relay(function.id, summary, relay))
}

fn amend_posts(
    proof: &mut AllocationDeclaration,
    facts: &mut TypedCallAllocationFacts,
    amend: fn(&mut Post),
) {
    for witness in proof.boundary[0]
        .iter_mut()
        .flat_map(|group| &mut group.alternatives)
    {
        amend(&mut witness.post);
    }
    let mut rebuilt = Lane::Bottom;
    let _: Result<(), Infallible> = facts.success.visit_compatible(
        &ProjectionCongruence::new(&facts.ports),
        |_| Ok(None),
        |path, product| {
            let mut groups = product.components().to_vec();
            for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
                amend(post);
            }
            rebuilt = rebuilt.union(&Lane::guarded(
                Guard::new(path.iter().copied()).unwrap(),
                Product::new(groups).unwrap(),
            ));
            Ok(())
        },
    );
    facts.success = rebuilt;
}

struct Case<'a> {
    relation: &'a str,
    parameters: &'a [PublicCallParameterSummary],
    proof: &'a Arc<AllocationDeclaration>,
    replay: &'a TypedCallAllocationFacts,
    slots: usize,
    guard: Guard,
    product: &'a Product,
}

impl Case<'_> {
    fn value(&self, (parameter, path): Path) -> PortId {
        entry_value_port(&self.replay.ports, parameter, path)
            .unwrap_or_else(|| panic!("{}: no value port for {parameter}{path:?}", self.relation))
    }

    fn port(&self, port: EntryPort) -> PortId {
        PortId(
            self.replay
                .ports
                .iter()
                .position(|p| *p == port)
                .unwrap_or_else(|| panic!("{}: no {port:?}", self.relation)) as u32,
        )
    }

    fn edge(&self, holder: Path, selector: CallField) -> CellPort {
        CellPort::Edge(ObjectRef::Entry(self.value(holder)), selector)
    }

    fn expect_posts(&self, expected: BTreeSet<Snapshot>) {
        // A product represents a factored whole post. Check every combination
        // in this one selected presentation, including absence of extra edits.
        let mut actual = vec![Snapshot::default()];
        for group in self.product.components() {
            let mut next = Vec::new();
            for prefix in actual {
                for post in &group.alternatives {
                    let mut row = prefix.clone();
                    row.add(post, self.relation);
                    next.push(row);
                }
            }
            actual = next;
        }
        assert_eq!(
            actual.into_iter().collect::<BTreeSet<_>>(),
            expected,
            "{}",
            self.relation
        );
    }

    fn expect_exact_witnesses(&self, presentation: &Presentation<'_>) {
        let replay = whole_posts(
            self.product
                .components()
                .iter()
                .map(|group| group.alternatives.iter()),
        );
        // Select every live witness, including ones the replay tuple did not
        // use. Within a coupled component a witness is indivisible; only
        // different components may be combined independently.
        let sealed = whole_posts(self.proof.boundary[0].iter().map(|group| {
            group
                .alternatives
                .iter()
                .filter(|witness| presentation.reaches(&witness.condition))
                .map(|witness| &witness.post)
        }));
        for (side, have, need) in [("seal", &sealed, &replay), ("replay", &replay, &sealed)] {
            assert!(
                have.is_subset(need),
                "{}: {side} has unmatched whole posts: {:#?}\nother side: {need:#?}",
                self.relation,
                have.difference(need).collect::<Vec<_>>(),
            );
        }
    }

    fn reject(&self, reason: &str, mutate: impl Fn(&mut Post) -> bool) {
        let mut groups = self.product.components().to_vec();
        let mut changed = false;
        for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
            changed |= mutate(post);
        }
        assert!(changed, "{}: no post for {reason}", self.relation);
        let mut wrong = self.replay.clone();
        wrong.success = Lane::guarded(self.guard.clone(), Product::new(groups).unwrap());
        assert!(
            self.admit(None, &wrong).is_ok(),
            "{}: malformed negative for {reason}: {wrong:#?}",
            self.relation
        );
        assert!(
            self.admit(Some(self.proof), &wrong).is_err(),
            "{}: admitted {reason}: {wrong:#?}",
            self.relation
        );
    }

    fn admit(
        &self,
        proof: Option<&Arc<AllocationDeclaration>>,
        facts: &TypedCallAllocationFacts,
    ) -> Result<bool, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
        CallAllocationAdmission::new(
            self.parameters,
            proof,
            Some(facts),
            Some((Some(self.slots), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    }
}

fn whole_posts<'a, I: Iterator<Item = &'a Post> + Clone>(
    groups: impl Iterator<Item = I>,
) -> BTreeSet<Post> {
    let mut rows = vec![Post::default()];
    for alternatives in groups {
        if alternatives.clone().next().is_none() {
            // At a reachable outcome, no applicable edit in a component
            // leaves its entry state unchanged.
            continue;
        }
        rows = rows
            .into_iter()
            .flat_map(|prefix| {
                alternatives.clone().map(move |post| {
                    let mut row = prefix.clone();
                    row.bindings.extend_from_slice(&post.bindings);
                    row.cells.extend_from_slice(&post.cells);
                    row.families.extend_from_slice(&post.families);
                    row.results.extend_from_slice(&post.results);
                    row.retained.extend_from_slice(&post.retained);
                    if !post.coverage.clauses().is_empty() {
                        match &mut row.coverage {
                            Coverage::Complete => row.coverage = post.coverage.clone(),
                            Coverage::Unresolved(cuts) => {
                                cuts.extend_from_slice(post.coverage.clauses());
                            }
                        }
                    }
                    row
                })
            })
            .collect();
    }
    rows.into_iter()
        .map(|mut row| {
            row.bindings.sort_unstable();
            row.cells.sort_unstable();
            row.families.sort_unstable();
            row.results.sort_unstable();
            row.retained.sort_unstable();
            if let Coverage::Unresolved(cuts) = &mut row.coverage {
                cuts.sort_unstable();
            }
            row
        })
        .collect()
}

struct Presentation<'a> {
    ports: &'a [EntryPort],
    congruence: &'a ProjectionCongruence,
    observe: &'a dyn Fn(Predicate) -> Option<bool>,
}

impl Presentation<'_> {
    fn reaches(&self, lane: &Lane) -> bool {
        Lane::visit_compatible_guards(
            self.congruence,
            [lane],
            |test| Ok((self.observe)(test)),
            |_| Err(()),
        )
        .is_err()
    }

    fn conditions<K: Ord>(
        &self,
        clauses: impl IntoIterator<Item = (K, Lane)>,
    ) -> BTreeMap<K, Lane> {
        let mut reach = BTreeMap::new();
        for (key, condition) in clauses {
            let combined = reach.entry(key).or_insert(Lane::Bottom);
            let _: Result<(), Infallible> = Lane::visit_compatible_guards(
                self.congruence,
                [&condition],
                |test| Ok((self.observe)(test)),
                |path| {
                    let route = Lane::guarded(
                        Guard::new(path.iter().copied()).unwrap(),
                        Product::default(),
                    );
                    *combined = combined.union(&route);
                    Ok(())
                },
            );
        }
        reach
    }

    fn expect_same_reach<K: Ord + std::fmt::Debug>(
        &self,
        relation: &str,
        kind: &str,
        sealed: BTreeMap<K, Lane>,
        replay: BTreeMap<K, Lane>,
    ) {
        for (side, lower, upper) in [("seal", &sealed, &replay), ("replay", &replay, &sealed)] {
            for (key, condition) in lower {
                let other = upper.get(key).unwrap_or(&Lane::Bottom);
                for extra in condition.subtract_reach(other, self.ports, self.congruence) {
                    assert!(
                        !self.reaches(&extra),
                        "{relation}: {side}-only executed {kind} {key:?} at {extra:#?}\n\
                         seal: {sealed:#?}\nreplay: {replay:#?}",
                    );
                }
            }
        }
    }

    fn expect_permissions(
        &self,
        relation: &str,
        sealed: &[PermissionRequirement],
        replay: &[PermissionRequirement],
    ) {
        let conditions = |requirements: &[PermissionRequirement]| {
            self.conditions(requirements.iter().map(|requirement| {
                let guard = Lane::guarded(requirement.guard.clone(), Product::default());
                let condition = match &requirement.prefix {
                    Some(prefix) => guard.append_reach(prefix.clone()),
                    None => guard,
                };
                (requirement.target.clone(), condition)
            }))
        };
        self.expect_same_reach(
            relation,
            "permission",
            conditions(sealed),
            conditions(replay),
        );
    }

    fn expect_retention(
        &self,
        relation: &str,
        sealed: &BTreeMap<usize, Lane>,
        replay: &BTreeMap<usize, Vec<Lane>>,
    ) {
        self.expect_same_reach(
            relation,
            "retention",
            self.conditions(sealed.iter().map(|(&formal, lane)| (formal, lane.clone()))),
            self.conditions(
                replay.iter().flat_map(|(&formal, lanes)| {
                    lanes.iter().map(move |lane| (formal, lane.clone()))
                }),
            ),
        );
    }
}

fn for_cases(
    fixture: &ResultFixture,
    effect: &str,
    primary_role: Role,
    cases: impl IntoIterator<Item = (&'static str, &'static str, usize)>,
    check: impl Fn(&str, &Case<'_>),
) {
    let (checker, indexes) = fixture.indexed();
    for (name, relation, slots) in cases {
        let relation = format!("{effect} / {relation}");
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let (replay, retention) = index
            .evaluate_with_retention_trace(&checker, function)
            .unwrap_or_else(|error| {
                panic!(
                    "{relation}: HIR replay: {error:?}\nfrozen ports: {:?}",
                    index.ports
                )
            });
        let proof = index
            .authored
            .declaration()
            .unwrap_or_else(|| panic!("{relation}: no structural declaration for {replay:#?}"));
        assert_eq!(replay.error, Lane::Bottom, "{relation}");
        // Check that the conditioned replay trace projects to the public may-set.
        assert_eq!(
            replay.may_retain,
            retention.keys().copied().collect::<Vec<_>>(),
            "{relation}: executed retention differs"
        );
        let present = |test: Predicate| match test {
            Predicate::Role(port, role) => {
                let formal = port.parameter(&replay.ports);
                role == if formal == 0 {
                    primary_role
                } else {
                    Role::Slot
                }
            }
            Predicate::Writable(_) => true,
            Predicate::Equal(..) | Predicate::DerivedFrom(..) => false,
        };
        let congruence = ProjectionCongruence::new(&replay.ports);
        let observe = |test| Some(present(test));
        let presentation = Presentation {
            ports: &replay.ports,
            congruence: &congruence,
            observe: &observe,
        };
        assert_eq!(
            presentation.reaches(&proof.outcome_reach[0]),
            presentation.reaches(&replay.success),
            "{relation}: selected success reach differs",
        );
        assert_eq!(
            presentation.reaches(&proof.outcome_reach[1]),
            presentation.reaches(&replay.error),
            "{relation}: selected error reach differs",
        );
        presentation.expect_permissions(&relation, &proof.permissions, &replay.permissions);
        presentation.expect_retention(&relation, &proof.executed_retention, &retention);
        let mut visit_count = 0;
        let _: Result<(), Infallible> = replay.success.visit_compatible(
            &congruence,
            // Use distinct entry locations and live slots; formal spelling
            // alone would not prove disjointness in the exported relation.
            |test| Ok(Some(present(test))),
            |path, product| {
                let guard = Guard::new(path.iter().copied()).unwrap();
                // The sealed gateway needs explicit local paths for both
                // the returned product and the independent permission prefixes.
                let mut presented = replay.clone();
                presented.success = Lane::guarded(guard.clone(), product.clone());
                presented.permissions.retain_mut(|requirement| {
                    if !requirement
                        .guard
                        .literals()
                        .iter()
                        .all(|&(test, truth)| present(test) == truth)
                    {
                        return false;
                    }
                    let Some(prefix) = &requirement.prefix else {
                        return true;
                    };
                    // Select the prefix at the write, not from the final
                    // outcome path: it may test facts the outcome omits.
                    let mut explicit = None;
                    let _: Result<(), Infallible> = prefix.visit_compatible(
                        &congruence,
                        |test| Ok(Some(present(test))),
                        |path, product| {
                            assert!(
                                explicit.is_none(),
                                "{relation}: multiple paths for one permission prefix"
                            );
                            explicit = Some(Lane::guarded(
                                Guard::new(path.iter().copied()).unwrap(),
                                product.clone(),
                            ));
                            Ok(())
                        },
                    );
                    let executed = explicit.is_some();
                    requirement.prefix = explicit;
                    executed
                });
                presented.permissions.sort_unstable();
                presented.permissions.dedup();
                let case = Case {
                    relation: &relation,
                    parameters: &checker.public_call_summaries[&function.id].parameters,
                    proof,
                    replay: &presented,
                    slots,
                    guard,
                    product,
                };
                assert!(
                    case.admit(Some(proof), &presented)
                        .unwrap_or_else(|error| panic!(
                            "{relation}: {error:?}\n{proof:#?}\n{presented:#?}"
                        )),
                    "{relation}: gateway did not install a transfer"
                );
                case.expect_exact_witnesses(&presentation);
                check(name, &case);
                visit_count += 1;
                Ok(())
            },
        );
        assert_eq!(
            visit_count, 1,
            "{relation}: expected one returning presentation: {replay:#?}"
        );
    }
}

type FamilyEffect = (
    FamilyPort,
    FamilyStrength,
    BTreeSet<(MemberSource, Occurrence)>,
);

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Snapshot {
    cells: BTreeSet<(CellPort, CellStrength, BTreeSet<Option<PortId>>)>,
    families: BTreeSet<FamilyEffect>,
    results: BTreeSet<(usize, MemberSource)>,
    bindings: BTreeSet<(ObjectRef, BindingEdit)>,
    cuts: BTreeSet<OpaqueClause>,
    retained: BTreeSet<MemberSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MemberSource {
    Entry(PortId),
    Routed(usize, Box<[CallField]>),
}

impl MemberSource {
    fn object(object: &ObjectRef, relation: &str) -> Self {
        match object {
            ObjectRef::Entry(port) => Self::Entry(*port),
            ObjectRef::RoutedFamily(ExportPort::Cell(path), _) => {
                Self::Routed(path.index, path.path.clone().into_boxed_slice())
            }
            other => panic!("{relation}: unexpected allocation {other:?}"),
        }
    }

    fn value(value: &ValueRef, relation: &str) -> Self {
        let ValueSource::Allocation(object) = &value.source else {
            panic!("{relation}: expected allocation, got {:?}", value.source);
        };
        Self::object(object, relation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BindingEdit {
    OwnSlot,
    Link(ObjectRef),
    Projected(CellPort),
}

impl Snapshot {
    fn add(&mut self, post: &Post, relation: &str) {
        let source = |value: &ValueRef| match value.source {
            ValueSource::Allocation(ObjectRef::Entry(port)) => port,
            ref other => panic!("{relation}: expected entry allocation, got {other:?}"),
        };
        assert!(
            post.retained.iter().all(|(object, _)| object.is_family()),
            "{relation}: unexpected retained allocation: {post:?}"
        );
        self.retained.extend(
            post.retained
                .iter()
                .map(|(object, _)| MemberSource::object(object, relation)),
        );
        for cut in post.coverage.clauses() {
            assert!(self.cuts.insert(cut.clone()), "{relation}: duplicate cut");
        }
        for (cell, edit) in &post.cells {
            let (strength, values) = match edit {
                CellPost::Replace(values) => (CellStrength::Replace, values),
                CellPost::WeakJoin(values) => (CellStrength::WeakJoin, values),
            };
            assert!(
                self.cells.insert((
                    cell.clone(),
                    strength,
                    values.iter().map(|v| v.as_ref().map(source)).collect()
                )),
                "{relation}: duplicate cell edit"
            );
        }
        for (family, edit) in &post.families {
            let (strength, values) = match edit {
                FamilyPost::Extend(values) => (FamilyStrength::Extend, values),
                FamilyPost::ReplaceAll(values) => (FamilyStrength::ReplaceAll, values),
            };
            assert!(
                self.families.insert((
                    family.clone(),
                    strength,
                    values
                        .iter()
                        .map(|(v, occ)| (MemberSource::value(v, relation), *occ))
                        .collect()
                )),
                "{relation}: duplicate family edit"
            );
        }
        for (target, edit) in &post.bindings {
            let edit = match edit {
                BindingPost::OwnSlot => BindingEdit::OwnSlot,
                BindingPost::Link(source, _) => BindingEdit::Link(source.clone()),
                BindingPost::Projected(cell, _) => BindingEdit::Projected(cell.clone()),
            };
            assert!(
                self.bindings.insert((target.clone(), edit)),
                "{relation}: duplicate binding"
            );
        }
        for (slot, value) in &post.results {
            assert!(
                self.results
                    .insert((*slot, MemberSource::value(value, relation))),
                "{relation}: duplicate result"
            );
        }
    }

    fn cell(
        &mut self,
        case: &Case<'_>,
        holder: Path,
        selector: CallField,
        strength: CellStrength,
        sources: &[Path],
    ) {
        self.cells.insert((
            case.edge(holder, selector),
            strength,
            sources.iter().map(|&path| Some(case.value(path))).collect(),
        ));
    }

    fn pin(&mut self, case: &Case<'_>, wrapper: usize, cell: CellPort) {
        self.bindings.insert((
            ObjectRef::Entry(case.port(EntryPort::Wrapper(wrapper))),
            BindingEdit::Projected(cell),
        ));
        self.cells.insert((
            CellPort::Terminal(case.port(EntryPort::Terminal(wrapper))),
            CellStrength::Replace,
            BTreeSet::from([None]),
        ));
    }
}

const CELL_TYPES: &str = "Item = |text String|\nHolder = |item Item, other Item|\n";
const CELL_CASES: &[(&str, &str, &str, &str)] = &[
    (
        "write_exact",
        "outgoing edit / exact",
        "    ~holder.item = left\n",
        "",
    ),
    (
        "write_below",
        "outgoing edit / below (entry anchor)",
        "    ~holder.item.text = marker\n",
        "",
    ),
    (
        "write_above",
        "outgoing edit / above",
        "    ~outer.inner = holder\n",
        "",
    ),
    (
        "write_disjoint",
        "outgoing edit / disjoint",
        "    ~holder.other = left\n",
        "",
    ),
    (
        "load_exact",
        "value load / exact",
        "",
        "Item:    return holder.item",
    ),
    (
        "load_below",
        "value load / below",
        "",
        "String, String:    return holder.item.text, holder.other.text",
    ),
    (
        "load_above",
        "value load / above",
        "",
        "Holder:    return holder",
    ),
    (
        "load_disjoint",
        "value load / disjoint",
        "",
        "Item:    return holder.other",
    ),
    (
        "pin_exact",
        "binding / exact cell distinct from its wrapper",
        "    ~watch = holder.item\n",
        "",
    ),
    (
        "pin_below",
        "binding / below (anchored projected wrapper)",
        "    ~watch = holder.item.text\n",
        "",
    ),
    (
        "pin_after",
        "binding / below after replacing its holder",
        "    ~watch = holder.item.text\n",
        "",
    ),
    (
        "pin_above",
        "binding / above",
        "    ~watch = outer.inner\n",
        "",
    ),
    (
        "pin_disjoint",
        "binding / disjoint",
        "    ~watch = holder.other\n",
        "",
    ),
];

fn cell_matrix(strength: CellStrength, native: bool) {
    let mut source = if native {
        CELL_TYPES.to_owned()
    } else {
        "@donor Item, Holder, effect\n".to_owned()
    };
    source.push_str("Outer = |inner Holder|\n");
    let cases = CELL_CASES
        .iter()
        .filter(|case| case.0 != "pin_after" || !native && strength == CellStrength::Replace);
    for &(name, _, before, ret) in cases.clone() {
        let (returns, ret) = ret.split_once(':').unwrap_or(("", ""));
        let returns = if returns.is_empty() {
            String::new()
        } else {
            format!(" -> {returns}")
        };
        let holder = if name == "pin_above" {
            "outer.inner"
        } else {
            "holder"
        };
        let effect = if native {
            format!("~{holder}.item = incoming")
        } else {
            format!("effect(~{holder}, incoming)")
        };
        let watch = match name {
            "pin_above" => "Holder",
            "pin_below" | "pin_after" => "String",
            _ => "Item",
        };
        let writes = if name == "pin_after" {
            format!("    {effect}\n{before}")
        } else {
            format!("{before}    {effect}\n")
        };
        write!(source, "{name} |holder ~Holder, incoming Item, left Item, outer ~Outer, marker String, watch ~{watch}|{returns}:\n{writes}{ret}\n;\n").unwrap();
    }
    let fixture = if native {
        ResultFixture::new(&source)
    } else {
        imported(
            "$export\nItem = |text String|\n$export\nHolder = |item Item, other Item|\n$export\neffect |holder ~Holder, incoming Item|:\n    ~holder.item = incoming\n;\n",
            &source,
            true,
            |_, proof, facts| {
                if strength == CellStrength::WeakJoin {
                    amend_posts(proof, facts, |post| {
                        for (_, edit) in &mut post.cells {
                            let CellPost::Replace(values) = edit else {
                                panic!("expected donor store")
                            };
                            *edit = CellPost::WeakJoin(std::mem::take(values));
                        }
                    });
                }
            },
        )
    };
    let rows = cases.map(|&(name, relation, _, _)| {
        let slots = match name {
            "load_below" => 2,
            name if name.starts_with("load_") => 1,
            _ => 0,
        };
        (name, relation, slots)
    });
    let label = match (native, strength) {
        (true, _) => "native projected store",
        (false, CellStrength::Replace) => "dispatched Replace",
        (false, CellStrength::WeakJoin) => "dispatched WeakJoin",
    };
    for_cases(&fixture, label, Role::Slot, rows, |name, case| {
        let root: Path = if name == "pin_above" {
            (3, &[FIRST])
        } else {
            (0, &[])
        };
        let mut post = Snapshot::default();
        if name == "write_exact" && strength == CellStrength::WeakJoin {
            post.cell(
                case,
                root,
                FIRST,
                CellStrength::Replace,
                &[(1, &[]), (2, &[])],
            );
        } else {
            post.cell(case, root, FIRST, strength, &[(1, &[])]);
        }
        match name {
            "write_exact" => {}
            "write_below" => post.cell(
                case,
                (0, &[FIRST]),
                FIRST,
                CellStrength::Replace,
                &[(4, &[])],
            ),
            "write_above" => post.cell(case, (3, &[]), FIRST, CellStrength::Replace, &[root]),
            "pin_exact" => post.pin(case, 5, case.edge(root, FIRST)),
            "pin_below" => post.pin(case, 5, case.edge((0, &[FIRST]), FIRST)),
            "pin_after" => {
                let stale = case.edge((0, &[FIRST]), FIRST);
                let actual = case.edge((1, &[]), FIRST);
                post.pin(case, 5, actual.clone());
                case.reject(
                    "the old detached holder as the new projected binding target",
                    |post| {
                        let Some((_, BindingPost::Projected(target, _))) =
                            post.bindings.iter_mut().find(|(owner, _)| {
                                *owner == ObjectRef::Entry(case.port(EntryPort::Wrapper(5)))
                            })
                        else {
                            return false;
                        };
                        assert_eq!(*target, actual);
                        *target = stale.clone();
                        true
                    },
                );
            }
            "pin_above" => post.pin(case, 5, case.edge((3, &[]), FIRST)),
            "pin_disjoint" => post.pin(case, 5, case.edge(root, SECOND)),
            "write_disjoint" => post.cell(case, root, SECOND, CellStrength::Replace, &[(2, &[])]),
            "load_exact" | "load_below" | "load_above" | "load_disjoint" => {
                let routes: &[Path] = match (name, strength) {
                    ("load_exact", CellStrength::Replace) => &[(1, &[])],
                    ("load_exact", CellStrength::WeakJoin) => &[(0, &[FIRST]), (1, &[])],
                    ("load_below", CellStrength::Replace) => &[(1, &[FIRST])],
                    ("load_below", CellStrength::WeakJoin) => {
                        &[(0, &[FIRST, FIRST]), (1, &[FIRST])]
                    }
                    ("load_above", _) => &[(0, &[])],
                    ("load_disjoint", _) => &[(0, &[SECOND])],
                    _ => unreachable!(),
                };
                if name == "load_below" {
                    let unrelated = case.value((0, &[SECOND, FIRST]));
                    post.results.insert((1, MemberSource::Entry(unrelated)));
                    case.reject(
                        "the disjoint field as a source of the rewritten prefix load",
                        |post| {
                            let Some((_, value)) =
                                post.results.iter_mut().find(|(slot, _)| *slot == 0)
                            else {
                                return false;
                            };
                            value.source = ValueSource::Allocation(ObjectRef::Entry(unrelated));
                            true
                        },
                    );
                    if strength == CellStrength::Replace {
                        let stale = case.value((0, &[FIRST, FIRST]));
                        case.reject(
                            "the killed entry prefix as a source of the descendant load",
                            |post| {
                                let Some((_, value)) =
                                    post.results.iter_mut().find(|(slot, _)| *slot == 0)
                                else {
                                    return false;
                                };
                                value.source = ValueSource::Allocation(ObjectRef::Entry(stale));
                                true
                            },
                        );
                    }
                }
                if strength == CellStrength::WeakJoin {
                    let edge = case.edge(root, FIRST);
                    case.reject("a strong kill of the preserved entry payload", |post| {
                        let Some((_, edit)) = post.cells.iter_mut().find(|(cell, _)| *cell == edge)
                        else {
                            return false;
                        };
                        let CellPost::WeakJoin(values) = edit else {
                            return false;
                        };
                        *edit = CellPost::Replace(std::mem::take(values));
                        true
                    });
                }
                case.expect_posts(
                    routes
                        .iter()
                        .map(|&route| {
                            let mut post = post.clone();
                            post.results
                                .insert((0, MemberSource::Entry(case.value(route))));
                            post
                        })
                        .collect(),
                );
                return;
            }
            _ => unreachable!(),
        }
        case.expect_posts(BTreeSet::from([post]));
    });
}

fn typed_effect(
    summary: &mut PublicCallSummary,
    proof: &mut AllocationDeclaration,
    facts: &mut TypedCallAllocationFacts,
    ports: Vec<EntryPort>,
    post: Post,
    permission: Option<PermissionTarget>,
) {
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    let support = SupportId(0);
    let reach = Lane::Returning(Product::default());
    let permissions: Vec<_> = permission
        .into_iter()
        .map(|target| PermissionRequirement {
            target,
            guard: Guard::default(),
            prefix: None,
        })
        .collect();
    *proof = AllocationDeclaration {
        ports: ports.clone().into(),
        port_supports: vec![support; ports.len()].into(),
        support_count: 1,
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([support]),
                alternatives: vec![BoundaryWitness {
                    condition: reach,
                    post: post.clone(),
                }],
            }],
            Vec::new(),
        ],
        permissions: permissions.clone(),
        ..Default::default()
    };
    *facts = TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives: vec![post],
            }])
            .unwrap(),
        ),
        permissions,
        ..Default::default()
    };
}

fn value_port(parameter: usize) -> EntryPort {
    EntryPort::Value {
        parameter,
        path: Box::default(),
    }
}

fn supplied(port: PortId) -> ValueRef {
    ValueRef {
        source: ValueSource::Allocation(ObjectRef::Entry(port)),
        access: PathAccess::default(),
        dependencies: Vec::new(),
    }
}

#[test]
fn authored_effect_matrix_slot_write_supplies_the_live_wrapper_load() {
    let fixture = imported(
        "$export\neffect |dest ~String, incoming String|:\n    return\n;\n",
        "@donor effect\nrelay |dest ~String, incoming String| -> String:\n    effect(~dest, incoming)\n    return dest\n;\n",
        false,
        |summary, proof, facts| {
            let post = Post {
                cells: vec![(
                    CellPort::Slot(ObjectRef::Entry(PortId(0))),
                    CellPost::Replace(vec![Some(supplied(PortId(1)))]),
                )],
                ..Default::default()
            };
            typed_effect(
                summary,
                proof,
                facts,
                vec![EntryPort::Wrapper(0), value_port(1)],
                post.clone(),
                None,
            );
            let support = SupportId(0);
            let slot = Guard::new([(Predicate::Role(PortId(0), Role::Slot), true)]).unwrap();
            proof
                .observations
                .entry(support)
                .or_default()
                .wrappers
                .push((PortId(0), 0));
            let reached = Lane::guarded(slot.clone(), Product::default());
            proof.outcome_reach[0] = reached.clone();
            proof.boundary[0][0].alternatives[0].condition = reached;
            facts.success = Lane::guarded(
                slot,
                Product::new(vec![Component {
                    support,
                    alternatives: vec![post],
                }])
                .unwrap(),
            );
        },
    );
    for_cases(
        &fixture,
        "exact slot write",
        Role::Slot,
        [("relay", "live load", 1)],
        |_, case| {
            let incoming = ValueSource::Allocation(ObjectRef::Entry(case.value((1, &[]))));
            let stale = ValueSource::Allocation(ObjectRef::Entry(case.value((0, &[]))));
            case.reject("returning the old live slot payload", |post| {
                let Some((_, value)) = post.results.first_mut() else {
                    return false;
                };
                assert_eq!(value.source, incoming);
                value.source = stale.clone();
                true
            });
        },
    );
}

const MAP: &str = "{String = Item}";
const FAMILY_CASES: &[(&str, &str, &str, usize)] = &[
    ("family_exact", "outgoing edit / exact", "", 0),
    (
        "family_above",
        "outgoing edit / above",
        "    ~carrier.rows = rows\n",
        0,
    ),
    (
        "family_disjoint",
        "outgoing edit / disjoint",
        "    ~carrier.other = rows\n",
        0,
    ),
    (
        "member_exact",
        "value load / exact",
        "Item:\n    selected = rows.get(\"key\") catch:\n        return prior\n    ;\n    return selected\n",
        1,
    ),
    (
        "member_below",
        "value load / below",
        "String:\n    selected = rows.get(\"key\") catch:\n        return prior.text\n    ;\n    return selected.text\n",
        1,
    ),
    (
        "member_above",
        "value load / above",
        "{String = Item}:\n    return rows\n",
        1,
    ),
    (
        "member_disjoint",
        "value load / disjoint",
        "{String = Item}:\n    return carrier.other\n",
        1,
    ),
    (
        "pin_above",
        "binding / above (receiver's projected wrapper)",
        "    ~watch = carrier.rows\n",
        0,
    ),
    (
        "pin_disjoint",
        "binding / disjoint",
        "    ~watch = carrier.other\n",
        0,
    ),
];

fn family_matrix() {
    let mut source = format!("@donor Item, effect\nCarrier = |rows {MAP}, other {MAP}|\n");
    for &(name, _, body, slots) in FAMILY_CASES {
        let (returns, body) = if slots == 0 {
            ("", body)
        } else {
            body.split_once(':').unwrap()
        };
        let returns = if slots == 0 {
            String::new()
        } else {
            format!(" -> {returns}")
        };
        let body = if matches!(name, "family_disjoint" | "pin_above" | "pin_disjoint") {
            format!("{body}    effect(~carrier.rows, incoming)\n")
        } else if slots == 0 {
            format!("{body}    effect(~rows, incoming)\n")
        } else {
            format!("    effect(~rows, incoming)\n{body}")
        };
        write!(source, "{name} |rows ~{MAP}, incoming Item, prior Item, carrier ~Carrier, watch ~{MAP}|{returns}:\n{body};\n").unwrap();
    }
    // The source language's named map reset clears both families. A nonempty
    // Elem-only reset is an imported ABI operation, as is this exact Extend.
    let donor = format!(
        "$export\nItem = |text String|\n$export\neffect |rows ~{MAP}, incoming Item|:\n    return\n;\n"
    );
    for strength in [FamilyStrength::Extend, FamilyStrength::ReplaceAll] {
        let fixture = imported(&donor, &source, false, |summary, proof, facts| {
            let members = vec![(supplied(PortId(1)), Occurrence::AtMostOnce)];
            let edit = match strength {
                FamilyStrength::Extend => FamilyPost::Extend(members),
                FamilyStrength::ReplaceAll => FamilyPost::ReplaceAll(members),
            };
            typed_effect(
                summary,
                proof,
                facts,
                vec![
                    value_port(0),
                    value_port(1),
                    EntryPort::Edge(PortId(0), CallField::Elem),
                ],
                Post {
                    families: vec![(
                        FamilyPort {
                            receiver: ObjectRef::Entry(PortId(0)),
                            selector: CallField::Elem,
                        },
                        edit,
                    )],
                    ..Default::default()
                },
                Some(PermissionTarget::Referent(PortId(0))),
            );
        });
        let label = match strength {
            FamilyStrength::Extend => "family Extend",
            FamilyStrength::ReplaceAll => "family ReplaceAll",
        };
        for_cases(
            &fixture,
            label,
            Role::Slot,
            FAMILY_CASES
                .iter()
                .map(|&(name, relation, _, slots)| (name, relation, slots)),
            |name, case| {
                let (formal, receiver): Path =
                    if matches!(name, "family_disjoint" | "pin_above" | "pin_disjoint") {
                        (3, &[FIRST])
                    } else {
                        (0, &[])
                    };
                let family = FamilyPort {
                    receiver: ObjectRef::Entry(case.value((formal, receiver))),
                    selector: CallField::Elem,
                };
                let mut post = Snapshot::default();
                let mut members = BTreeSet::from([(
                    MemberSource::Entry(case.value((1, &[]))),
                    Occurrence::AtMostOnce,
                )]);
                let mut member_path = receiver.to_vec();
                member_path.push(CallField::Elem);
                if strength == FamilyStrength::Extend
                    && entry_value_port(&case.replay.ports, formal, &member_path).is_none()
                {
                    let old = MemberSource::Routed(formal, member_path.into_boxed_slice());
                    post.retained.insert(old.clone());
                    members.insert((old, Occurrence::MaybeMany));
                }
                post.families.insert((family.clone(), strength, members));
                let routes: &[Path] = match name {
                    "family_exact" => {
                        let supplied =
                            ValueSource::Allocation(ObjectRef::Entry(case.value((1, &[]))));
                        case.reject(
                            "changing Extend into a kill or the reset into Extend",
                            |post| {
                                let Some((_, edit)) = post
                                    .families
                                    .iter_mut()
                                    .find(|(target, _)| *target == family)
                                else {
                                    return false;
                                };
                                *edit = match edit {
                                    FamilyPost::Extend(members) => {
                                        members.retain(|(value, _)| value.source == supplied);
                                        post.retained.clear();
                                        FamilyPost::ReplaceAll(std::mem::take(members))
                                    }
                                    FamilyPost::ReplaceAll(members) => {
                                        FamilyPost::Extend(std::mem::take(members))
                                    }
                                };
                                true
                            },
                        );
                        &[]
                    }
                    "family_above" => {
                        post.cell(case, (3, &[]), FIRST, CellStrength::Replace, &[(0, &[])]);
                        &[]
                    }
                    "family_disjoint" => {
                        post.cell(case, (3, &[]), SECOND, CellStrength::Replace, &[(0, &[])]);
                        &[]
                    }
                    "member_exact" if strength == FamilyStrength::Extend => {
                        &[(1, &[]), (2, &[]), (0, &[CallField::Elem])]
                    }
                    "member_exact" => &[(1, &[]), (2, &[])],
                    "member_below" if strength == FamilyStrength::Extend => {
                        &[(1, &[FIRST]), (2, &[FIRST]), (0, &[CallField::Elem, FIRST])]
                    }
                    "member_below" => &[(1, &[FIRST]), (2, &[FIRST])],
                    "member_above" => &[(0, &[])],
                    "member_disjoint" => &[(3, &[SECOND])],
                    "pin_above" | "pin_disjoint" => {
                        let selector = if name == "pin_above" { FIRST } else { SECOND };
                        post.pin(case, 4, case.edge((3, &[]), selector));
                        &[]
                    }
                    _ => unreachable!(),
                };
                if matches!(name, "member_exact" | "member_below") {
                    let receiver =
                        ReceiverDependency::Known(vec![ObjectRef::Entry(case.value((0, &[])))]);
                    let fallback = case.value((
                        2,
                        if name == "member_exact" {
                            &[]
                        } else {
                            &[FIRST]
                        },
                    ));
                    for (_, result) in case
                        .product
                        .components()
                        .iter()
                        .flat_map(|group| &group.alternatives)
                        .flat_map(|post| &post.results)
                    {
                        if result.source == ValueSource::Allocation(ObjectRef::Entry(fallback)) {
                            assert!(
                                !result.dependencies.contains(&receiver),
                                "the catch return is not a lookup"
                            );
                        } else {
                            assert!(
                                result.dependencies.contains(&receiver),
                                "the selected occurrence keeps its receiver loan"
                            );
                        }
                    }
                    case.reject("dropping the selected member's receiver loan", |post| {
                        let mut changed = false;
                        for (_, result) in &mut post.results {
                            let prior = result.dependencies.len();
                            result.dependencies.retain(|loan| *loan != receiver);
                            changed |= prior != result.dependencies.len();
                        }
                        changed
                    });
                }
                if routes.is_empty() {
                    case.expect_posts(BTreeSet::from([post]));
                } else {
                    case.expect_posts(
                        routes
                            .iter()
                            .map(|&path| {
                                let mut post = post.clone();
                                post.results
                                    .insert((0, MemberSource::Entry(case.value(path))));
                                post
                            })
                            .collect(),
                    );
                }
            },
        );
    }
}

fn binding_cut(dest: PortId, source: PortId) -> OpaqueClause {
    OpaqueClause {
        destination: OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(dest))),
        access: PathAccess::default(),
        sources: OpaqueSources {
            links: vec![source],
            ..Default::default()
        },
    }
}

const BINDING_CASES: &[(&str, &str, usize)] = &[
    ("binding_exact", "binding / exact wrapper", 0),
    ("binding_disjoint", "binding / disjoint wrapper", 0),
    ("write_below", "outgoing edit / below (entry anchor)", 0),
    ("write_disjoint", "outgoing edit / disjoint", 0),
    ("load_disjoint", "value load / disjoint", 1),
];

fn binding_matrix() {
    let donor = "$export\nItem = |text String|\n$export\neffect |dest ~Item, incoming ~Item|:\n    return\n;\n";
    let relay = r#"
@donor Item, effect
binding_exact |dest ~Item, incoming ~Item|:
    effect(~dest, ~incoming)
;
write_below |dest ~Item, incoming ~Item, marker String|:
    ~dest.text = marker
    effect(~dest, ~incoming)
;
binding_disjoint |dest ~Item, incoming ~Item, watcher ~String, spare ~Item|:
    ~watcher = spare.text
    effect(~dest, ~incoming)
;
write_disjoint |dest ~Item, incoming ~Item, spare ~Item, marker String|:
    ~spare.text = marker
    effect(~dest, ~incoming)
;
load_disjoint |dest ~Item, incoming ~Item, spare Item| -> String:
    effect(~dest, ~incoming)
    return spare.text
;
load_exact |dest ~Item, incoming ~Item| -> Item:
    effect(~dest, ~incoming)
    return dest
;
load_below |dest ~Item, incoming ~Item, spare Item| -> String, String:
    effect(~dest, ~incoming)
    return dest.text, spare.text
;
"#;
    for (opaque, native) in [(false, false), (true, false), (false, true)] {
        let fixture = if native {
            ResultFixture::new(
                &relay
                    .replace("@donor Item, effect", "Item = |text String|")
                    .replace("effect(~dest, ~incoming)", "~dest = incoming"),
            )
        } else {
            imported(donor, relay, false, |summary, proof, facts| {
                let mut post = Post::default();
                if opaque {
                    post.coverage = Coverage::Unresolved(vec![binding_cut(PortId(0), PortId(1))]);
                } else {
                    post.bindings.push((
                        ObjectRef::Entry(PortId(0)),
                        BindingPost::Link(
                            ObjectRef::Entry(PortId(1)),
                            RetainedRoute {
                                access: PathAccess {
                                    restriction: Some(Permission::Writable),
                                    derived_from: None,
                                },
                                dependencies: Vec::new(),
                            },
                        ),
                    ));
                }
                typed_effect(
                    summary,
                    proof,
                    facts,
                    vec![EntryPort::Wrapper(0), EntryPort::Wrapper(1)],
                    post,
                    None,
                );
            })
        };
        // An opaque suffix with an unobserved own-slot payload cannot prove
        // an exact terminal/descendant load; no passing cell is counted for it.
        let rebased = [
            ("load_exact", "value load / exact", 1),
            ("load_below", "value load / below", 2),
        ];
        let cases = BINDING_CASES
            .iter()
            .copied()
            .chain(rebased.into_iter().take(if opaque { 0 } else { 2 }));
        let label = match (opaque, native) {
            (true, _) => "opaque binding suffix",
            (_, true) => "native whole assignment",
            _ => "exact Link",
        };
        for_cases(&fixture, label, Role::Slot, cases, |name, case| {
            let mut post = Snapshot::default();
            let dest = case.port(EntryPort::Wrapper(0));
            let incoming = case.port(EntryPort::Wrapper(1));
            if opaque {
                post.cuts.insert(binding_cut(dest, incoming));
            } else {
                post.bindings.insert((
                    ObjectRef::Entry(dest),
                    BindingEdit::Link(ObjectRef::Entry(incoming)),
                ));
                if native {
                    post.cells.insert((
                        CellPort::Terminal(case.port(EntryPort::Terminal(0))),
                        CellStrength::Replace,
                        BTreeSet::from([None]),
                    ));
                }
            }
            match name {
                "binding_exact" if opaque => {
                    case.reject("strengthening a bounded suffix to an exact link", |post| {
                        if post.coverage.clauses().is_empty() {
                            return false;
                        }
                        post.coverage = Default::default();
                        post.bindings.push((
                            ObjectRef::Entry(dest),
                            BindingPost::Link(
                                ObjectRef::Entry(incoming),
                                RetainedRoute {
                                    access: PathAccess {
                                        restriction: Some(Permission::ReadOnly),
                                        derived_from: None,
                                    },
                                    dependencies: Vec::new(),
                                },
                            ),
                        ));
                        true
                    });
                }
                "binding_exact" => {}
                "binding_disjoint" => post.pin(case, 2, case.edge((3, &[]), FIRST)),
                "write_below" => {
                    post.cell(case, (0, &[]), FIRST, CellStrength::Replace, &[(2, &[])])
                }
                "write_disjoint" => {
                    post.cell(case, (2, &[]), FIRST, CellStrength::Replace, &[(3, &[])])
                }
                "load_disjoint" => {
                    post.results
                        .insert((0, MemberSource::Entry(case.value((2, &[FIRST])))));
                }
                "load_exact" => {
                    post.results
                        .insert((0, MemberSource::Entry(case.value((1, &[])))));
                }
                "load_below" => {
                    let unrelated = case.value((2, &[FIRST]));
                    post.results
                        .insert((0, MemberSource::Entry(case.value((1, &[FIRST])))));
                    post.results.insert((1, MemberSource::Entry(unrelated)));
                    case.reject(
                        "the unrelated binding's value as the rebound descendant",
                        |post| {
                            let Some((_, value)) =
                                post.results.iter_mut().find(|(slot, _)| *slot == 0)
                            else {
                                return false;
                            };
                            value.source = ValueSource::Allocation(ObjectRef::Entry(unrelated));
                            true
                        },
                    );
                }
                _ => unreachable!(),
            }
            case.expect_posts(BTreeSet::from([post]));
        });
    }
}

fn exact_binding_variants() {
    let project = imported(
        "$export\nItem = |text String|\n$export\nCarrier = |item Item|\n$export\neffect |dest ~Item, from ~Carrier|:\n    return\n;\n",
        r#"
@donor Item, Carrier, effect
pin_only |dest ~Item, carrier ~Carrier|:
    effect(~dest, ~carrier)
;
pin_load |dest ~Item, carrier ~Carrier| -> Item:
    effect(~dest, ~carrier)
    return dest
;
pin_descendant |dest ~Item, carrier ~Carrier| -> String:
    effect(~dest, ~carrier)
    return dest.text
;
"#,
        false,
        |summary, proof, facts| {
            typed_effect(
                summary,
                proof,
                facts,
                vec![
                    EntryPort::Wrapper(0),
                    value_port(1),
                    EntryPort::Edge(PortId(1), FIRST),
                ],
                Post {
                    bindings: vec![(
                        ObjectRef::Entry(PortId(0)),
                        BindingPost::Projected(
                            CellPort::Edge(ObjectRef::Entry(PortId(1)), FIRST),
                            RetainedRoute {
                                access: PathAccess {
                                    restriction: Some(Permission::Writable),
                                    derived_from: None,
                                },
                                dependencies: Vec::new(),
                            },
                        ),
                    )],
                    ..Default::default()
                },
                None,
            );
        },
    );
    for_cases(
        &project,
        "exact Projected",
        Role::Slot,
        [
            ("pin_only", "binding / exact wrapper", 0),
            ("pin_load", "value load / exact", 1),
            ("pin_descendant", "value load / below", 1),
        ],
        |name, case| {
            let mut post = Snapshot::default();
            post.bindings.insert((
                ObjectRef::Entry(case.port(EntryPort::Wrapper(0))),
                BindingEdit::Projected(case.edge((1, &[]), FIRST)),
            ));
            let result = match name {
                "pin_only" => None,
                "pin_load" => Some(case.value((1, &[FIRST]))),
                "pin_descendant" => Some(case.value((1, &[FIRST, FIRST]))),
                _ => unreachable!(),
            };
            if let Some(result) = result {
                post.results.insert((0, MemberSource::Entry(result)));
            }
            case.expect_posts(BTreeSet::from([post]));
        },
    );

    let reset = imported(
        "$export\neffect |dest ~String|:\n    return\n;\n",
        "@donor effect\nreset |dest ~String|:\n    effect(~dest)\n;\n",
        false,
        |summary, proof, facts| {
            typed_effect(
                summary,
                proof,
                facts,
                vec![EntryPort::Wrapper(0)],
                Post {
                    bindings: vec![(ObjectRef::Entry(PortId(0)), BindingPost::OwnSlot)],
                    ..Default::default()
                },
                None,
            );
        },
    );
    // Only a prior alias distinguishes this effect from leaving a slot alone.
    for_cases(
        &reset,
        "exact OwnSlot",
        Role::WholeAlias,
        [("reset", "binding / exact wrapper", 0)],
        |_, case| {
            case.expect_posts(BTreeSet::from([Snapshot {
                bindings: BTreeSet::from([(
                    ObjectRef::Entry(case.port(EntryPort::Wrapper(0))),
                    BindingEdit::OwnSlot,
                )]),
                ..Default::default()
            }]));
        },
    );
}

#[test]
fn authored_effect_matrix_cells() {
    for (strength, native) in [
        (CellStrength::Replace, false),
        (CellStrength::WeakJoin, false),
        (CellStrength::Replace, true),
    ] {
        cell_matrix(strength, native);
    }
}

#[test]
fn authored_effect_matrix_families() {
    family_matrix();
}

#[test]
fn authored_effect_matrix_bindings() {
    binding_matrix();
}

#[test]
fn authored_effect_matrix_exact_binding_variants() {
    exact_binding_variants();
}

#[test]
fn authored_effect_matrix_executed_retention_and_permission() {
    let fixture = ResultFixture::new(
        r#"
Holder = |field I32|
relay |holder ~Holder, source ~I32|:
    ~source = 7
    ~holder.field = source
;
"#,
    );
    for_cases(
        &fixture,
        "native scalar retention",
        Role::Slot,
        [("relay", "both writes execute and the source is retained", 0)],
        |_, case| {
            assert_eq!(case.replay.may_retain, [1]);
            let field = case.port(EntryPort::Edge(case.value((0, &[])), FIRST));
            assert_eq!(
                case.replay
                    .permissions
                    .iter()
                    .map(|requirement| requirement.target.clone())
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([
                    PermissionTarget::Cell(field),
                    PermissionTarget::Cell(case.port(EntryPort::Terminal(1))),
                ])
            );
        },
    );
}

#[test]
fn authored_effect_matrix_named_opaque_cell_and_family() {
    let cell = |holder| OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), FIRST));
    let family = |holder| {
        OutputPort::Family(FamilyPort {
            receiver: ObjectRef::Entry(holder),
            selector: CallField::Elem,
        })
    };
    for (kind, ty, definition, selector, output) in [
        (
            "named opaque cell",
            "Holder",
            "$export\nHolder = |field String|\n",
            FIRST,
            cell as fn(PortId) -> OutputPort,
        ),
        (
            "named opaque family",
            "{String}",
            "",
            CallField::Elem,
            family,
        ),
    ] {
        let imports = if definition.is_empty() {
            "effect"
        } else {
            "Holder, effect"
        };
        let cut = |holder| OpaqueClause {
            destination: OpaqueDestination::Location(output(holder)),
            access: PathAccess {
                restriction: Some(Permission::ReadOnly),
                derived_from: None,
            },
            sources: OpaqueSources::default(),
        };
        let fixture = imported(
            &format!("{definition}$export\neffect |holder ~{ty}|:\n    return\n;\n"),
            &format!("@donor {imports}\nrelay |holder ~{ty}|:\n    effect(~holder)\n;\n"),
            false,
            |summary, proof, facts| {
                typed_effect(
                    summary,
                    proof,
                    facts,
                    vec![value_port(0), EntryPort::Edge(PortId(0), selector)],
                    Post {
                        coverage: Coverage::Unresolved(vec![cut(PortId(0))]),
                        ..Default::default()
                    },
                    Some(PermissionTarget::Cell(PortId(1))),
                );
            },
        );
        for_cases(
            &fixture,
            kind,
            Role::Slot,
            [("relay", "outgoing bounded edit / exact", 0)],
            |_, case| {
                let holder = case.value((0, &[]));
                case.expect_posts(BTreeSet::from([Snapshot {
                    cuts: BTreeSet::from([cut(holder)]),
                    ..Default::default()
                }]));
                let target = PermissionTarget::Cell(case.port(EntryPort::Edge(holder, selector)));
                assert!(!case.replay.permissions.is_empty());
                assert!(
                    case.replay
                        .permissions
                        .iter()
                        .all(|requirement| requirement.target == target),
                    "{}: wrong authority for the bounded edit",
                    case.relation
                );
            },
        );
    }
}

#[test]
fn authored_effect_matrix_general_writable_reach_fails_closed() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        AuthoredCounter, FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let fixture = imported(
        "$export\nPair = |left Bool, right Bool|\n$export\neffect |pair ~Pair|:\n    return\n;\n",
        r#"
@donor Pair, effect
relay |pair ~Pair| -> Bool, Bool:
    effect(~pair)
    return pair.left, pair.right
;
"#,
        false,
        |summary, proof, facts| {
            let bound = ReachBound {
                roots: vec![PortId(0)],
                region: ReachKind::EntryStructure,
                types: vec![CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool)],
            };
            typed_effect(
                summary,
                proof,
                facts,
                vec![value_port(0)],
                Post {
                    coverage: Coverage::Unresolved(vec![OpaqueClause {
                        destination: OpaqueDestination::WritableReach(bound.clone()),
                        access: PathAccess::default(),
                        sources: OpaqueSources::default(),
                    }]),
                    ..Default::default()
                },
                Some(PermissionTarget::Reach(bound)),
            );
        },
    );
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    assert_eq!(index.authored, AuthoredEvidence::Unsupported);
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        let counters = [
            AuthoredCounter::DispatchWritableReach,
            AuthoredCounter::DispatchEffects,
            AuthoredCounter::LatticeUnsupported,
        ]
        .map(FrontendCounter::BorrowAuthored);
        let counts = frontend_counter_test_values(&counters);
        assert!(counts.iter().all(|&count| count > 0), "{counts:?}");
    }
    // The donor passed sealed import admission. Plain replay actually reaches
    // both descendants of the mutable pair; rejecting the seal is not an
    // excuse to forget this imported effect.
    let replay = index
        .evaluate_canonical(&checker, function)
        .expect("plain replay");
    let mut touched = BTreeSet::new();
    super::test_support::for_each_post(&replay.success, |post| {
        for (slot, value) in &post.results {
            if value.source == ValueSource::Scalar(ScalarSource::Independent) {
                touched.insert(*slot);
            }
        }
    });
    assert_eq!(touched, BTreeSet::from([0, 1]), "{replay:#?}");
}

#[test]
fn authored_effect_matrix_equal_sibling_permission_keeps_its_route() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use crate::compiler_frontend::public_call_summary::typed::guard::IdentityKind;

    let fixture = imported(
        "$export\nItem = |text String|\n$export\nHolder = |item Item, other Item|\n$export\neffect |holder ~Holder, incoming Item|:\n    ~holder.item = incoming\n;\n",
        r#"
@donor Item, Holder, effect
Outer = |inner Holder|
write_below |holder ~Holder, incoming Item, left Item, outer ~Outer, marker String, watch ~Item|:
    ~holder.item.text = marker
    effect(~holder, incoming)
;
"#,
        true,
        |_, _, _| {},
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "write_below");
    let index = &indexes[&function.id];
    let (replay, retention) = index
        .evaluate_with_retention_trace(&checker, function)
        .unwrap();
    let proof = index.authored.declaration().unwrap();
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let left = entry_value_port(&replay.ports, 0, &[FIRST]).unwrap();
    let right = entry_value_port(&replay.ports, 0, &[SECOND]).unwrap();
    let port = replay
        .ports
        .iter()
        .position(|port| *port == EntryPort::Edge(right, FIRST))
        .unwrap();
    let extra = PermissionTarget::Cell(PortId(port as u32));
    let congruence = ProjectionCongruence::new(&replay.ports);
    let written = PortId(
        replay
            .ports
            .iter()
            .position(|port| *port == EntryPort::Edge(left, FIRST))
            .unwrap() as u32,
    );
    let basis = replay
        .permissions
        .iter()
        .find_map(|requirement| {
            if requirement.target != PermissionTarget::Cell(written) {
                return None;
            }
            let basis = congruence.close(requirement.guard.literals())?;
            (basis.meaning(Predicate::Equal(IdentityKind::Allocation, left, right)) == Some(true))
                .then_some(basis)
        })
        .expect("the written sibling remains a distinct permission target");
    let observe = |test| basis.meaning(test);
    let presentation = Presentation {
        ports: &replay.ports,
        congruence: &congruence,
        observe: &observe,
    };
    presentation.expect_permissions("equal siblings", &proof.permissions, &replay.permissions);
    presentation.expect_retention("equal siblings", &proof.executed_retention, &retention);
    let mut count = 0;
    let _: Result<(), Infallible> = replay.success.visit_compatible(
        &congruence,
        |test| Ok(basis.meaning(test)),
        |path, product| {
            let mut presented = replay.clone();
            presented.success =
                Lane::guarded(Guard::new(path.iter().copied()).unwrap(), product.clone());
            presented.permissions.retain(|requirement| {
                requirement
                    .guard
                    .literals()
                    .iter()
                    .all(|&(test, truth)| basis.meaning(test) == Some(truth))
            });
            assert!(
                presented
                    .permissions
                    .iter()
                    .all(|requirement| requirement.target != extra)
            );
            let admit = |seal| {
                CallAllocationAdmission::new(
                    parameters,
                    seal,
                    Some(&presented),
                    Some((Some(0), false)),
                    None,
                )
                .map(|admission| admission.has_transfer())
            };
            assert!(admit(None).unwrap());
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            reset_frontend_counters();
            assert!(admit(Some(proof)).expect("the actual sibling route seals"));
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            assert_eq!(
                frontend_counter_test_values(&[
                    FrontendCounter::BorrowAuthoredPermissionCongruentCell,
                ]),
                [0]
            );
            count += 1;
            Ok(())
        },
    );
    assert!(count > 0);
}
