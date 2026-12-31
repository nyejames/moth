//! Typed Vec arena and parent-linked scope frames for AST local declarations.
//!
//! WHAT: `ScopeArena` owns every frame created during one AST parse context (a module,
//!       function body, template, or constant block) in a single contiguous allocation.
//!       Each frame gets a stable `ScopeFrameId` and a parent link, replacing the
//!       previous `Rc<ScopeFrame>` chain with index-based navigation.
//!
//! WHY: `Rc<ScopeFrame>` required a separate heap allocation for every frame and forced
//!      whole-frame cloning via `Rc::make_mut` whenever a child scope added a local.
//!      A typed Vec arena keeps frames in one allocation, makes parent relationships
//!      explicit, and lets `ScopeContext` clone only the current frame when necessary.
//!
//! ## Mutation rules
//!
//! - The arena is reachable through `Rc<RefCell<ScopeArena>>` held by every clone of a
//!   `ScopeContext`, but borrow guards are never exposed through parser APIs.
//! - `ScopeContext::clone()` allocates a copy of the current frame so that later
//!   `add_var` calls on the clone mutate the copy, not the original frame.
//! - Child contexts share ancestor frame IDs; only the current frame of each context is
//!   mutable from that context.

use super::*;
use crate::compiler_frontend::ast::numeric_construction::{
    NumericBindingId, NumericConstructionDomainId,
};
use crate::compiler_frontend::ast::statements::functions::CallbackContract;
use crate::compiler_frontend::instrumentation::add_ast_counter;
use crate::compiler_frontend::instrumentation::frontend_counters::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tokenizer::tokens::{SourceTokens, TokenIndex, TokenRange};
use crate::compiler_frontend::utilities::token_scan::typed_default_sites;
use std::sync::Arc;

/// Stable ID for a scope frame inside a `ScopeArena`.
///
/// IDs are created only by `ScopeArena::alloc_frame` and are valid only within the
/// arena that produced them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ScopeFrameId(u32);

impl ScopeFrameId {
    /// Return the ID as a `usize` for indexing into `ScopeArena::frames`.
    pub(crate) fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Typed Vec arena that owns all frames for one AST parse context.
///
/// WHAT: stores every scope frame in a single contiguous allocation. Frames are append-only
///       in their local declarations and immutable in their parent links.
/// WHY: avoids per-frame `Rc` allocations and makes the no-shadowing frame chain cheap to
///      traverse during name resolution.
pub(crate) struct ScopeArena {
    frames: Vec<ScopeFrame>,
    pub(super) constant_owner: Option<PathId>,
    // The span only recognises repeat visits in this parse. Only the ordinal leaves the arena.
    literal_sites: FxHashMap<SourceSpan, u32>,
    /// Only actual constant headers can publish new default authors.
    pub(crate) default_owner: Option<TokenRange>,
    default_sites: Vec<TokenIndex>,
    /// Contracts of the callback parameters in scope, by their unique binding path.
    ///
    /// WHY: a binding row carries only the function type, while a call through the slot needs its
    ///      names, access and defaults, including from a closure nested in the receiver.
    callbacks: FxHashMap<PathId, (TypeId, Arc<CallbackContract>)>,
    /// Completed numeric bindings that a waiting closure may read.
    ///
    /// WHY: a closure is its own numeric domain, so it can't resolve a pending slot itself, and a
    ///      cloned frame keeps its copy of a slot pending after the original is upgraded.
    completed_numerics: FxHashMap<PendingNumericSlot, Rc<Declaration>>,
}

pub(crate) type PendingNumericSlot = (NumericConstructionDomainId, NumericBindingId);

impl ScopeArena {
    /// Build an empty arena.
    pub(crate) fn new() -> Self {
        Self {
            frames: Vec::new(),
            constant_owner: None,
            literal_sites: FxHashMap::default(),
            default_owner: None,
            default_sites: Vec::new(),
            callbacks: FxHashMap::default(),
            completed_numerics: FxHashMap::default(),
        }
    }

    /// Build an arena with pre-allocated frame storage.
    ///
    /// WHAT: reserves capacity for the arena's frame Vec before any root frame is allocated.
    /// WHY: capacity estimates should reduce Vec growth without changing frame IDs, parent links,
    ///      name lookup, or diagnostics. Initial capacity is recorded once so the capacity
    ///      counter represents total allocated frame storage, not only later growth.
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        let frames = Vec::with_capacity(capacity);
        let allocated_capacity = frames.capacity();

        if allocated_capacity > 0 {
            add_frontend_counter(FrontendCounter::ScopeArenaCapacity, allocated_capacity);
        }

        Self {
            frames,
            constant_owner: None,
            literal_sites: FxHashMap::default(),
            default_owner: None,
            default_sites: Vec::new(),
            callbacks: FxHashMap::default(),
            completed_numerics: FxHashMap::default(),
        }
    }

    pub(super) fn completed_numeric(&self, slot: PendingNumericSlot) -> Option<&Rc<Declaration>> {
        self.completed_numerics.get(&slot)
    }

    pub(crate) fn publish_completed_numeric(
        &mut self,
        slot: PendingNumericSlot,
        declaration: Rc<Declaration>,
    ) {
        self.completed_numerics.insert(slot, declaration);
    }

    pub(super) fn callback(&self, binding: &PathId) -> Option<&(TypeId, Arc<CallbackContract>)> {
        self.callbacks.get(binding)
    }

    pub(super) fn register_callback(
        &mut self,
        binding: PathId,
        type_id: TypeId,
        contract: Arc<CallbackContract>,
    ) {
        self.callbacks.insert(binding, (type_id, contract));
    }

    /// Lexical rank among typed defaults in this initializer. Retained operands
    /// can finish out of order, so neither completion order nor offsets are stable.
    pub(crate) fn default_site(
        &mut self,
        tokens: &SourceTokens,
        index: TokenIndex,
    ) -> Result<Option<(PathId, u32)>, InfrastructureFailure> {
        let (Some(owner), Some(range)) = (self.constant_owner, self.default_owner) else {
            return Ok(None);
        };
        let missing = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Typed default outside its defining initializer",
            )
        };
        if self.default_sites.is_empty() {
            self.default_sites = typed_default_sites(tokens.cursor(range).map_err(|_| missing())?);
        }
        let ordinal = self
            .default_sites
            .binary_search(&index)
            .map_err(|_| missing())?;
        Ok(Some((owner, ordinal as u32)))
    }

    pub(crate) fn literal_site(&mut self, span: SourceSpan) -> (Option<PathId>, u32) {
        // There cannot be more distinct openings than tokens in this source.
        let next = self.literal_sites.len() as u32;
        (
            self.constant_owner,
            *self.literal_sites.entry(span).or_insert(next),
        )
    }

    /// Allocate a root frame with a pre-allocated declaration buffer.
    ///
    /// WHAT: seeds the root frame with capacity for declarations. The capacity is local
    ///       policy derived from the actual scope shape (for example a function parameter
    ///       count), not an externally-plumbed estimate.
    pub(crate) fn alloc_root_frame_with_capacity(&mut self, capacity: usize) -> ScopeFrameId {
        let id = self.next_id();
        let previous_capacity = self.frames.capacity();
        self.frames.push(ScopeFrame::root_with_capacity(capacity));
        self.record_frame_allocation(previous_capacity);
        id
    }

    /// Allocate a child frame linked to the provided parent.
    pub(crate) fn alloc_child_frame(&mut self, parent: ScopeFrameId) -> ScopeFrameId {
        let source = self.frame(parent);
        let child = ScopeFrame::new_child(parent, source);
        let id = self.next_id();
        let previous_capacity = self.frames.capacity();
        self.frames.push(child);
        self.record_frame_allocation(previous_capacity);
        id
    }

    /// Create a shallow copy of an existing frame with the same parent and declarations.
    ///
    /// WHAT: used by `ScopeContext::clone()` so that the cloned context can mutate its
    ///       own current frame without affecting the original context's frame.
    /// WHY: local declarations are stored as `Rc<Declaration>`; cloning the frame copies
    ///      only the `Rc` pointers and the name index, not the declaration payloads.
    pub(crate) fn clone_frame(&mut self, frame_id: ScopeFrameId) -> ScopeFrameId {
        let cloned = self.frames[frame_id.as_usize()].clone();
        let id = self.next_id();
        let previous_capacity = self.frames.capacity();
        self.frames.push(cloned);
        self.record_frame_allocation(previous_capacity);
        id
    }

    /// Return a shared reference to the frame with the given ID.
    pub(crate) fn frame(&self, frame_id: ScopeFrameId) -> &ScopeFrame {
        &self.frames[frame_id.as_usize()]
    }

    /// Return a mutable reference to the frame with the given ID.
    pub(crate) fn frame_mut(&mut self, frame_id: ScopeFrameId) -> &mut ScopeFrame {
        &mut self.frames[frame_id.as_usize()]
    }

    /// Resolve a name to the latest visible declaration in the frame chain.
    ///
    /// WHAT: checks the current frame first so the most recent local binding wins,
    ///       then walks parent frames until the name is found or the chain ends.
    /// WHY: Moth forbids shadowing, so there is never more than one visible binding
    ///      for a name; "latest" simply means "nearest ancestor that declares it".
    pub(crate) fn lookup(
        &self,
        frame_id: ScopeFrameId,
        name: &StringId,
    ) -> Option<(LocalDeclarationSlot, Option<SourceSpan>)> {
        let mut steps: usize = 0;
        let mut current_id = Some(frame_id);
        let mut visible = usize::MAX;

        while let Some(id) = current_id {
            let frame = self.frame(id);
            if let Some(indices) = frame.local_declarations_by_name.get(name)
                && let Some(index) = indices
                    .iter()
                    .rev()
                    .find(|&&index| (index as usize) < visible)
            {
                add_ast_counter(AstCounter::ScopeFrameLookupAncestorSteps, steps);
                let entry = &frame.local_declarations[*index as usize];
                return Some((entry.slot.clone(), entry.binding_span));
            }

            let Some(parent_id) = frame.parent else {
                add_ast_counter(AstCounter::ScopeFrameLookupAncestorSteps, steps);
                return None;
            };
            visible = frame.parent_len as usize;
            current_id = Some(parent_id);
            steps += 1;
        }

        None
    }

    /// Return whether a declaration identity is a body-local binding or parameter in the
    /// visible frame chain.
    pub(crate) fn contains_body_local(
        &self,
        frame_id: ScopeFrameId,
        declaration_id: PathId,
    ) -> bool {
        let mut current_id = Some(frame_id);
        while let Some(id) = current_id {
            let frame = self.frame(id);
            if frame.local_declarations.iter().any(|local| {
                let declaration = match &local.slot {
                    LocalDeclarationSlot::Ready(declaration) => Some(declaration),
                    LocalDeclarationSlot::Pending { binding, domain } => {
                        self.completed_numeric((*domain, *binding))
                    }
                };
                declaration.is_some_and(|local| local.id == declaration_id)
            }) {
                return true;
            }
            current_id = frame.parent;
        }
        false
    }

    /// Return whether a declaration is an explicit compile-time constant in this frame
    /// or any ancestor frame.
    ///
    /// WHAT: walks the parent chain to find a `#` declaration matching the given path.
    /// WHY: fixed-capacity type syntax must reject foldable runtime bindings while still
    ///      allowing visible explicit constants in any ancestor scope.
    pub(crate) fn is_explicit_compile_time_constant(
        &self,
        frame_id: ScopeFrameId,
        declaration: &Declaration,
    ) -> bool {
        let mut current_id = Some(frame_id);

        while let Some(id) = current_id {
            let frame = self.frame(id);
            if frame
                .explicit_compile_time_constant_declarations
                .as_ref()
                .is_some_and(|declarations| declarations.contains(&declaration.id))
            {
                return true;
            }
            current_id = frame.parent;
        }

        false
    }

    fn next_id(&self) -> ScopeFrameId {
        ScopeFrameId(self.frames.len() as u32)
    }

    /// Record one frame allocation and any growth in the arena's frame storage.
    ///
    /// WHAT: `ActualScopeFrames` counts every frame allocated through the arena,
    ///       including clone-isolation frames. `ScopeArenaCapacity` records only
    ///       capacity growth, so repeated pushes without Vec growth do not inflate it.
    /// WHY: these counters let benchmarks compare observed frame count and storage
    ///      growth against the token/header capacity estimates; they live on the arena
    ///      owner rather than scattered across context constructors.
    fn record_frame_allocation(&self, previous_capacity: usize) {
        increment_frontend_counter(FrontendCounter::ActualScopeFrames);

        let current_capacity = self.frames.capacity();
        if current_capacity > previous_capacity {
            add_frontend_counter(
                FrontendCounter::ScopeArenaCapacity,
                current_capacity - previous_capacity,
            );
        }
    }
}

/// Record only the frame that introduced a loop. Captures themselves already live in
/// that frame and pending numeric bindings can be upgraded before a nested call resumes.
#[derive(Clone, Copy)]
enum TemplateLoopScope {
    Ordinary,
    Slot(SourceSpan),
}

impl ScopeContext {
    pub(crate) fn enter_template_loop(&mut self, slot_header: Option<SourceSpan>) {
        let mut arena = self.arena.borrow_mut();
        let frame = arena.frame_mut(self.current_frame_id);
        if !frame.local_declarations.is_empty() {
            frame.template_loop = Some((
                slot_header.map_or(TemplateLoopScope::Ordinary, TemplateLoopScope::Slot),
                frame.local_declarations.len(),
            ));
        }
    }

    pub(crate) fn template_loop_bindings(
        &self,
    ) -> impl Iterator<Item = (PathId, Option<SourceSpan>)> + '_ {
        let arena = self.arena.borrow();
        let mut frame_id = Some(self.current_frame_id);
        let mut index = 0;
        std::iter::from_fn(move || {
            loop {
                let frame = arena.frame(frame_id?);
                if let Some((kind, count)) = frame.template_loop
                    && index < count
                {
                    let local = &frame.local_declarations[index];
                    index += 1;
                    let path = match &local.slot {
                        LocalDeclarationSlot::Ready(declaration) => declaration.id,
                        LocalDeclarationSlot::Pending { binding, domain }
                            if *domain == self.numeric_domain_id() =>
                        {
                            self.numeric_state().binding(*binding).path
                        }
                        LocalDeclarationSlot::Pending { .. } => continue,
                    };
                    return Some((
                        path,
                        match kind {
                            TemplateLoopScope::Ordinary => None,
                            TemplateLoopScope::Slot(span) => Some(span),
                        },
                    ));
                }
                frame_id = frame.parent;
                index = 0;
            }
        })
    }
}

impl Default for ScopeArena {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "scope_frame_tests.rs"]
mod scope_frame_tests;

/// One body-local frame slot.
///
/// WHAT: either the binding's current ready `Rc<Declaration>` or a compact ID into the
///       body-owned pending numeric construction table.
/// WHY: an unannotated numeric binding's single static type is selected from every
///      permitted use before defaults, so no `Declaration` (and no placeholder `TypeId`)
///      may exist while it is still pending. Lookup and the name index keep working for
///      both states without a parallel pending-name map or per-binding allocation.
#[derive(Clone)]
pub(crate) enum LocalDeclarationSlot {
    Ready(Rc<Declaration>),
    Pending {
        binding: NumericBindingId,
        /// The construction domain that owns `binding`.
        ///
        /// WHY: frame lookup walks parent chains, so a frame reached from another independent
        ///      body root could otherwise expose a dense binding ID that indexes a *different*
        ///      body's construction tables. Lookup compares this owner against the querying
        ///      context's domain before the ID can be used.
        domain: NumericConstructionDomainId,
    },
}

/// A body-local declaration paired with its authored binding-name source span.
///
/// WHAT: stores the frame slot alongside the exact span where the binding name was authored.
/// WHY: immutable assignment diagnostics add a secondary label at the original binding
///      declaration, not at the initializer expression. Synthetic declarations use `None`.
#[derive(Clone)]
pub(crate) struct LocalDeclaration {
    pub(crate) slot: LocalDeclarationSlot,
    pub(crate) binding_span: Option<SourceSpan>,
}

/// One layer of local declarations in the AST scope hierarchy.
///
/// WHAT: owns the declarations authored in this scope layer and an index of their names.
///       The `parent` link is a stable `ScopeFrameId` pointing to the enclosing frame,
///       which may itself have a parent.
/// WHY: child scopes inherit ancestor declarations through parent IDs instead of copying every
///      visible declaration into a new frame.
#[derive(Clone)]
pub(crate) struct ScopeFrame {
    /// Declarations authored in this frame, in source order.
    ///
    /// Local declarations are stored as `LocalDeclaration` entries so that `ScopeContext::clone()`
    /// can copy the current frame without cloning the declaration payloads, while
    /// ordinary lookup can hand out a cheap `Rc<Declaration>` without holding a borrow.
    local_declarations: Vec<LocalDeclaration>,

    /// Name index for the declarations in this frame only.
    local_declarations_by_name: FxHashMap<StringId, Vec<u32>>,

    /// Declarations authored with `#` that are visible to this frame and its descendants.
    ///
    /// WHAT: body-local explicit compile-time constants live here, just like ordinary
    ///       local declarations, and participate in parent-chain lookup. `None` means the
    ///       frame declares none, which is the common case for control-flow frames.
    /// Module constants live in the top-level `ResolvedConstantSet`; this path-keyed set owns only
    pub(crate) explicit_compile_time_constant_declarations: Option<Rc<FxHashSet<PathId>>>,

    template_loop: Option<(TemplateLoopScope, usize)>,

    /// Parent frame holding visible ancestor declarations.
    parent: Option<ScopeFrameId>,
    /// The parent may acquire more locals before a retained child resumes.
    /// Bound lookup by slot count, not slot value: pending upgrades stay visible.
    parent_len: u32,

    /// Frame depth from the root (root = 0).
    ///
    /// WHAT: used for instrumentation only; it does not affect name resolution.
    depth: usize,
}

impl ScopeFrame {
    /// Build the root frame with a pre-allocated declaration buffer.
    pub(crate) fn root_with_capacity(declarations_capacity: usize) -> Self {
        Self {
            local_declarations: Vec::with_capacity(declarations_capacity),
            local_declarations_by_name: FxHashMap::default(),
            explicit_compile_time_constant_declarations: None,
            template_loop: None,
            parent: None,
            parent_len: 0,
            depth: 0,
        }
    }

    /// Build a child frame linked to the provided parent.
    ///
    /// WHAT: creates a new empty frame whose parent chain includes all visible ancestor
    ///       declarations without copying them.
    fn new_child(parent: ScopeFrameId, source: &Self) -> Self {
        Self {
            local_declarations: Vec::new(),
            local_declarations_by_name: FxHashMap::default(),
            explicit_compile_time_constant_declarations: None,
            template_loop: None,
            parent: Some(parent),
            parent_len: source.local_declarations.len() as u32,
            depth: source.depth + 1,
        }
    }

    /// Return this frame's depth in the parent chain.
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    #[cfg(test)]
    /// Return the declarations authored in this frame only.
    pub(crate) fn local_declarations(&self) -> &[LocalDeclaration] {
        &self.local_declarations
    }

    #[cfg(test)]
    /// Return the total number of visible declarations across this frame and ancestors.
    ///
    /// WHAT: a diagnostic helper for tests and counters.
    pub(crate) fn total_declaration_count(&self, arena: &ScopeArena) -> usize {
        self.local_declarations.len()
            + self.parent.map_or(0, |parent_id| {
                arena.frame(parent_id).total_declaration_count(arena)
            })
    }

    /// Add a body-local declaration to this frame.
    ///
    /// WHAT: appends the declaration to this frame's vec, updates the name index, and
    ///       records insertion for instrumentation.
    /// WHY: callers must ensure they are mutating the correct frame; this method does
    ///      not walk the parent chain because additions always belong to the current scope.
    pub(crate) fn add_var(
        &mut self,
        declaration: Declaration,
        binding_span: Option<SourceSpan>,
        path_fork: &PathInternerFork,
    ) {
        if let Some(name) = path_fork.component(declaration.id) {
            let index = self.local_declarations.len() as u32;
            self.local_declarations_by_name
                .entry(name)
                .or_default()
                .push(index);
        }
        self.local_declarations.push(LocalDeclaration {
            slot: LocalDeclarationSlot::Ready(Rc::new(declaration)),
            binding_span,
        });
    }

    /// Insert one pending numeric binding into this frame's name index.
    ///
    /// WHAT: appends a `Pending` slot under the binding's authored name so the existing
    ///       name index and parent walk resolve it, exactly like a ready declaration.
    /// WHY: an eligible unannotated numeric binding must stay visible for later uses while
    ///      its single static type is still being collected, without a parallel pending-name
    ///      lookup and without fabricating a `Declaration`.
    pub(crate) fn add_pending_numeric_var(
        &mut self,
        binding_name: StringId,
        binding: NumericBindingId,
        domain: NumericConstructionDomainId,
        binding_span: Option<SourceSpan>,
    ) {
        let index = self.local_declarations.len() as u32;
        self.local_declarations_by_name
            .entry(binding_name)
            .or_default()
            .push(index);
        self.local_declarations.push(LocalDeclaration {
            slot: LocalDeclarationSlot::Pending { binding, domain },
            binding_span,
        });
    }

    /// Upgrade one pending slot in place once the binding's declaration is ready.
    ///
    /// WHAT: addresses the slot through the existing name index under the binding's
    ///       authored name, validates the candidate's pending binding/domain, then
    ///       replaces only the slot payload; the name index, authored binding identity
    ///       and frame position stay stable.
    /// WHY: completion must not disturb lookup order, shadowing rules or authored spans,
    ///      and must not rescan unrelated ready slots to reach its own pending entry.
    pub(crate) fn upgrade_pending_numeric_var(
        &mut self,
        binding_name: StringId,
        domain: NumericConstructionDomainId,
        binding: NumericBindingId,
        declaration: Rc<Declaration>,
    ) -> bool {
        let Some(indices) = self.local_declarations_by_name.get(&binding_name) else {
            return false;
        };
        let mut matched: Option<u32> = None;
        for index in indices {
            if let Some(entry) = self.local_declarations.get(*index as usize)
                && let LocalDeclarationSlot::Pending {
                    binding: slot_binding,
                    domain: slot_domain,
                } = &entry.slot
                && *slot_binding == binding
                && *slot_domain == domain
            {
                matched = Some(*index);
                break;
            }
        }
        let Some(matched) = matched else {
            return false;
        };
        self.local_declarations[matched as usize].slot = LocalDeclarationSlot::Ready(declaration);
        true
    }

    /// Add a body-local declaration authored with `#`.
    ///
    /// WHAT: records the explicit compile-time constant flag in this frame, then inserts
    ///       the declaration like an ordinary local.
    pub(crate) fn add_compile_time_var(
        &mut self,
        declaration: Declaration,
        binding_span: Option<SourceSpan>,
        path_fork: &PathInternerFork,
    ) {
        let declarations = self
            .explicit_compile_time_constant_declarations
            .get_or_insert_with(Default::default);
        Rc::make_mut(declarations).insert(declaration.id);

        self.add_var(declaration, binding_span, path_fork);
    }

    /// Replace the declarations in this frame.
    ///
    /// WHAT: rebuilds the name index and the declaration vec in one step. Used when a
    ///       function or entry body frame is initialised with parameter declarations.
    pub(crate) fn set_local_declarations(
        &mut self,
        declarations: Vec<Declaration>,
        path_fork: &PathInternerFork,
    ) {
        self.local_declarations_by_name = build_local_declarations_index(&declarations, path_fork);
        self.local_declarations = declarations
            .into_iter()
            .map(|declaration| LocalDeclaration {
                binding_span: declaration.binding_span,
                slot: LocalDeclarationSlot::Ready(Rc::new(declaration)),
            })
            .collect();
    }
}
fn build_local_declarations_index(
    declarations: &[Declaration],
    path_fork: &PathInternerFork,
) -> FxHashMap<StringId, Vec<u32>> {
    let mut index: FxHashMap<StringId, Vec<u32>> = FxHashMap::default();
    for (i, declaration) in declarations.iter().enumerate() {
        if let Some(name) = path_fork.component(declaration.id) {
            index.entry(name).or_default().push(i as u32);
        }
    }
    index
}
