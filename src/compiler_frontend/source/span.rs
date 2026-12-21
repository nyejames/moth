//! Exact compact source spans.
//!
//! WHAT: four-byte local spans, eight-byte global spans, one append-only extended table per
//!       source, and one borrowed resolver over both a live builder and a frozen table.
//! WHY:  tokens, diagnostics and syntax must carry exact half-open UTF-8 byte ranges without
//!       scanning source or guessing ends. Inline packing covers the common case; rare long or
//!       late ranges pay for one table entry.
//!
//! Producers append to one source's builder and resolve their own local spans through its
//! resolver. [`SourceSpan::byte_range`] resolves global spans through the owning database.
//! Line and column conversion belongs to `line_index`.
//!

use super::span_encoding::{
    DecodedSpan, decode_logical, encode_extended_index, encode_inline, fits_inline, load_logical,
    store_logical,
};
use super::{FrozenIdentityContext, FrozenSourceDatabase, SourceDatabase, SourceId, SourceRecord};
use crate::compiler_frontend::compiler_messages::CompilerStage;

use std::mem::size_of;
use std::num::NonZeroU32;

const _: () = assert!(size_of::<LocalSpan>() == 4);
const _: () = assert!(size_of::<Option<LocalSpan>>() == 4);
const _: () = assert!(size_of::<SourceSpan>() == 8);
const _: () = assert!(size_of::<Option<SourceSpan>>() == 8);
const _: () = assert!(size_of::<ExtendedSpan>() == 8);

/// Exact source-local half-open byte range, packed into four bytes.
///
/// A local span carries no source identity, so every resolver, builder and second operand it is
/// given must belong to the source that produced it. Pairing it with another source's extended
/// table resolves to that table's row instead, and no resolver can detect that. Database-backed
/// resolution knows the identity it looked the record up by, so it can name that source when a
/// span reaches an absent or too-short table; resolving through a bare record cannot, because a
/// [`SourceRecord`] carries no identity. [`SourceSpan`] is what a consumer crossing a source
/// boundary must hold: it checks that two operands name the same source before joining them.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalSpan(NonZeroU32);

/// Exact byte range in one identified source.
///
/// [`Self::byte_range`] resolves the compilation root's exact empty range directly. For other
/// spans it looks up the loaded record by source identity. Tests can check resolver ownership
/// with a source-qualified resolver.
///
/// The derived order is encoded identity order: source first, then the packed local word, not
/// byte-offset order across sources. It stays start-major for the inline spans the tokenizer
/// mints, and exists so a canonical evidence ledger can sort spans without a source resolver.
/// Use [`Self::byte_range`] to compare byte offsets.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceSpan {
    source: SourceId,
    local: LocalSpan,
}

/// One authored range whose endpoints came from the same source. An oversized cover
/// keeps both until the source owner can encode it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceSpanCover {
    pub(crate) anchor: Option<SourceSpan>,
    pub(crate) end: Option<SourceSpan>,
}

impl From<Option<SourceSpan>> for SourceSpanCover {
    fn from(anchor: Option<SourceSpan>) -> Self {
        Self { anchor, end: None }
    }
}

impl From<SourceSpan> for SourceSpanCover {
    fn from(anchor: SourceSpan) -> Self {
        Some(anchor).into()
    }
}

impl SourceSpanCover {
    pub(crate) fn between(first: SourceSpan, last: SourceSpan) -> Self {
        debug_assert_eq!(first.source(), last.source());
        if first == last {
            return Some(first).into();
        }
        let inline = first
            .local()
            .inline_range()
            .zip(last.local().inline_range())
            .and_then(|(left, right)| {
                LocalSpan::exact_inline(left.start(), right.end() - left.start())
            });
        match inline {
            Some(local) => Some(SourceSpan::new(first.source(), local)).into(),
            None => Self {
                anchor: Some(first),
                end: Some(last),
            },
        }
    }
}

/// Source-local overflow row holding an exact start and length that do not fit inline.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExtendedSpan {
    start: u32,
    length: u32,
}

/// Append-only extended-span table for one source that is still producing spans.
#[derive(Debug, Default)]
pub struct ExtendedSpanBuilder {
    entries: Vec<ExtendedSpan>,
}

/// Frozen extended-span table with no spare capacity.
#[derive(Debug)]
pub struct ExtendedSpanTable {
    /// Production readers resolve these entries through the owning source record.
    /// Tests may inspect a standalone table through its test-only resolver helper.
    entries: Box<[ExtendedSpan]>,
}

/// Borrowed view of extended entries used to resolve spans without freezing a live builder.
///
/// Producers resolve [`LocalSpan`] values through their own builder's resolver. Database-backed
/// resolution retains the source identity for error reporting. Tests can qualify a resolver
/// explicitly to check that a global span rejects another source's entries.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedSpanResolver<'a> {
    /// A live builder and a frozen table both present their entries here. Absent means the
    /// source's builder was never installed on its loaded record, which is a producer bug rather
    /// than a source with no extended spans: that source has an installed empty table.
    entries: Option<&'a [ExtendedSpan]>,
    /// Names the source when the caller knows its identity, so a compiler-bug panic can point at
    /// it. A `SourceRecord` carries no identity of its own, so the record-only form has none.
    source_identity: Option<SourceId>,
}

/// Exact half-open `[start, end)` byte range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResolvedByteRange {
    start: u32,
    end: u32,
}

/// An exact range that cannot be encoded as a `LocalSpan`.
///
/// The caller maps this onto the source-size / source-complexity diagnostic lane. This type
/// only names the offending range and why packing failed. Exhaustion of the extended table
/// ([`SpanCapacityReason::ExtendedTableFull`]) is terminal for the producing stage: the exact
/// range must survive in the mapped diagnostic and never be silently dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanCapacityError {
    start: u32,
    length: u32,
    reason: SpanCapacityReason,
}

/// Why an exact range could not be packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanCapacityReason {
    /// `start + length` is not representable as a `u32` end offset.
    EndUnrepresentable,
    /// The source's extended table cannot address another entry. Exhaustion is terminal for
    /// the producing stage; the failing exact range must surface in the mapped diagnostic.
    ExtendedTableFull,
}

impl SpanCapacityReason {
    /// Whether this packing failure belongs on the source-capacity diagnostic lane.
    pub(crate) const fn reports_as_source_diagnostic(self) -> bool {
        matches!(self, Self::ExtendedTableFull)
    }
}

/// Failure to join two global spans.
///
/// Returned by [`SourceSpan::join`] when inputs differ in source identity or capacity is exhausted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanJoinError {
    DifferentSources { left: SourceId, right: SourceId },
    Capacity(SpanCapacityError),
}

/// Lookup boundary used by exact global-span resolution.
///
/// Both mutable and frozen source owners implement this narrow source-record lookup, so a span
/// keeps one exact resolution API while the owner lifecycle changes at the identity boundary.
pub(crate) trait SourceSpanDatabase {
    fn source_record_for_span(&self, source: SourceId) -> &SourceRecord;

    /// Resolve one loaded record without turning an absent source into a compiler bug.
    ///
    /// WHY: a projection over generated sidecar spans can see a donor source identity the
    ///      requester's database does not own. That is ordinary absence, not corruption.
    fn try_source_record_for_span(&self, source: SourceId) -> Option<&SourceRecord>;
}

impl SourceSpanDatabase for SourceDatabase {
    fn source_record_for_span(&self, source: SourceId) -> &SourceRecord {
        self.source_record(source)
    }

    fn try_source_record_for_span(&self, source: SourceId) -> Option<&SourceRecord> {
        self.loaded_record(source)
    }
}

impl SourceSpanDatabase for FrozenSourceDatabase {
    fn source_record_for_span(&self, source: SourceId) -> &SourceRecord {
        self.source_record(source)
    }

    fn try_source_record_for_span(&self, source: SourceId) -> Option<&SourceRecord> {
        self.loaded_record(source)
    }
}

impl SourceSpanDatabase for FrozenIdentityContext {
    fn source_record_for_span(&self, source: SourceId) -> &SourceRecord {
        self.source_record(source)
    }

    fn try_source_record_for_span(&self, source: SourceId) -> Option<&SourceRecord> {
        self.try_source_record(source)
    }
}

/// A record's own resolver for its installed extended-span table.
fn record_resolver(
    source: &SourceRecord,
    source_identity: Option<SourceId>,
) -> ExtendedSpanResolver<'_> {
    ExtendedSpanResolver {
        entries: source
            .extended_spans
            .as_ref()
            .map(|table| table.entries.as_ref()),
        source_identity,
    }
}

/// Whether `inner` lies inside the inclusive authored range `start..=end`.
///
/// WHAT: requires all three spans to name one source, resolves them through that source's
///       record, and tests `start <= inner.start` and `inner.end <= end`.
/// WHY: local span words are only meaningful in their own source, so a same-line range in one
///      file must never match a witness in another. Absent or unloaded sources are a definite
///      miss, not a compiler bug, because generated sidecars may carry donor-domain spans that
///      the requester database does not own.
pub(crate) fn span_within<S: SourceSpanDatabase>(
    inner: SourceSpan,
    start: SourceSpan,
    end: SourceSpan,
    sources: &S,
) -> bool {
    if inner.source() != start.source() || start.source() != end.source() {
        return false;
    }
    let Some(record) = sources.try_source_record_for_span(inner.source()) else {
        return false;
    };
    let resolver = record_resolver(record, Some(inner.source()));
    let inner = inner.local().resolve_with(resolver);
    let start = start.local().resolve_with(resolver);
    let end = end.local().resolve_with(resolver);
    start.start() <= inner.start() && inner.end() <= end.end()
}

/// Inline-only form of [`span_within`].
///
/// WHY: focused fixtures lower without a source database. Their short authored spans still
///      resolve directly; a span stored in an extended row returns `None` so the caller keeps
///      the evidence instead of guessing.
pub(crate) fn inline_span_within(
    inner: SourceSpan,
    start: SourceSpan,
    end: SourceSpan,
) -> Option<bool> {
    if inner.source() != start.source() || start.source() != end.source() {
        return Some(false);
    }
    let inner = inner.local().inline_range()?;
    let start = start.local().inline_range()?;
    let end = end.local().inline_range()?;
    Some(start.start() <= inner.start() && inner.end() <= end.end())
}

/// Source owners a span-projection pass can resolve authored spans against.
///
/// WHAT: an optional frozen donor domain and an optional live build database.
/// WHY: base modules resolve through the live database; a materialised sidecar may carry spans
///      from its declaring domain, whose frozen owner is the only sound resolver. The inline
///      fallback covers focused fixtures that carry no database at all.
pub(crate) struct SpanResolutionSources<'a> {
    frozen: Option<&'a FrozenIdentityContext>,
    live: Option<&'a SourceDatabase>,
}

impl<'a> SpanResolutionSources<'a> {
    pub(crate) const fn new(
        live: Option<&'a SourceDatabase>,
        frozen: Option<&'a FrozenIdentityContext>,
    ) -> Self {
        Self { frozen, live }
    }

    #[cfg(test)]
    pub(crate) const fn empty() -> Self {
        Self {
            frozen: None,
            live: None,
        }
    }

    /// Whether the authored range covering `start..=end` contains `inner`.
    ///
    /// A supplied frozen declaring domain owns the spans. The same numeric source ID can name an
    /// unrelated source in the live build database.
    pub(crate) fn span_within(
        &self,
        inner: SourceSpan,
        start: SourceSpan,
        end: SourceSpan,
    ) -> bool {
        if let Some(frozen) = self.frozen {
            return span_within(inner, start, end, frozen);
        }
        if let Some(live) = self.live
            && span_within(inner, start, end, live)
        {
            return true;
        }
        inline_span_within(inner, start, end).unwrap_or(false)
    }
}

impl LocalSpan {
    /// The empty span at byte offset zero, for a synthetic token or anchor with no authored text.
    ///
    /// This is the one span a caller can name without the source's builder, because it always
    /// packs inline. It goes through the codec rather than a literal so the packing stays owned
    /// by `span_encoding`.
    pub fn source_start() -> Self {
        Self(store_logical(encode_inline(0, 0)))
    }

    /// Encode the exact half-open range `[start, start + length)`.
    ///
    /// Inline packing is used when the frozen 22/10 split can hold both values. Otherwise the
    /// range is appended to `extended` with no deduplication.
    pub fn exact(
        start: u32,
        length: u32,
        extended: &mut ExtendedSpanBuilder,
    ) -> Result<Self, SpanCapacityError> {
        if start.checked_add(length).is_none() {
            return Err(SpanCapacityError::end_unrepresentable(start, length));
        }

        if fits_inline(start, length) {
            let logical = encode_inline(start, length);
            return Ok(Self(store_logical(logical)));
        }

        let Some(logical) = u32::try_from(extended.entries.len())
            .ok()
            .and_then(encode_extended_index)
        else {
            return Err(SpanCapacityError::table_full(start, length));
        };

        extended.entries.push(ExtendedSpan { start, length });

        Ok(Self(store_logical(logical)))
    }

    /// Encode an exact range only when it fits the inline split.
    ///
    /// WHAT: packs a short span without borrowing a source's extended-span builder.
    /// WHY: parsers occasionally widen one token's span into a short operator lexeme, but they do
    /// not own the builder that would make an extended entry resolvable.
    pub(crate) fn exact_inline(start: u32, length: u32) -> Option<Self> {
        start
            .checked_add(length)
            .filter(|_| fits_inline(start, length))
            .map(|_| Self(store_logical(encode_inline(start, length))))
    }

    /// Resolve a span packed inline, leaving extended spans to their owning builder.
    pub(crate) fn inline_range(self) -> Option<ResolvedByteRange> {
        match decode_logical(load_logical(self.0)) {
            DecodedSpan::Inline { start, length } => {
                Some(ResolvedByteRange::from_start_length(start, length))
            }
            DecodedSpan::Extended { .. } => None,
        }
    }

    /// Resolve with a producer's live builder or a frozen table resolver.
    pub fn resolve_with(self, resolver: ExtendedSpanResolver<'_>) -> ResolvedByteRange {
        match decode_logical(load_logical(self.0)) {
            DecodedSpan::Inline { start, length } => {
                ResolvedByteRange::from_start_length(start, length)
            }

            DecodedSpan::Extended { index } => {
                let entry = resolver
                    .extended_entry(index)
                    .unwrap_or_else(|| resolver.report_unresolvable_index(index));

                ResolvedByteRange::from_start_length(entry.start, entry.length)
            }
        }
    }
}

impl LocalSpan {
    // The reserved-value test reads the packed logical word without exposing its representation.
    pub(super) fn logical_word(self) -> u32 {
        load_logical(self.0)
    }
    #[cfg(test)]
    pub(crate) fn is_extended(self) -> bool {
        matches!(
            decode_logical(self.logical_word()),
            DecodedSpan::Extended { .. }
        )
    }

    fn resolve_from_record(
        self,
        source: &SourceRecord,
        source_identity: SourceId,
    ) -> ResolvedByteRange {
        self.resolve_with(record_resolver(source, Some(source_identity)))
    }

    /// Smallest span covering both inputs.
    ///
    /// Both inputs are resolved before any append so the builder borrow stays clean. The cover
    /// is exact and may itself need an extended entry.
    pub fn join(
        self,
        other: Self,
        extended: &mut ExtendedSpanBuilder,
    ) -> Result<Self, SpanCapacityError> {
        let left = self.resolve_with(extended.resolver());
        let right = other.resolve_with(extended.resolver());

        let start = left.start().min(right.start());
        let end = left.end().max(right.end());
        let length = end - start;

        Self::exact(start, length, extended)
    }
}

impl SourceSpan {
    pub fn new(source: SourceId, local: LocalSpan) -> Self {
        Self { source, local }
    }

    pub fn source(self) -> SourceId {
        self.source
    }

    pub fn local(self) -> LocalSpan {
        self.local
    }

    /// Test exact resolution through a resolver qualified for this span's own source.
    ///
    /// # Panics
    /// Panics when the resolver claims a different source or claims none: a global span may
    /// never resolve through another source's extended table, because that reads a row of
    /// foreign source bytes.
    #[cfg(test)]
    pub fn resolve_with(self, resolver: ExtendedSpanResolver<'_>) -> ResolvedByteRange {
        self.reject_foreign_resolver(resolver);
        self.local.resolve_with(resolver)
    }

    /// Resolve against the source owner that owns this span's identity.
    ///
    /// Mutable [`SourceDatabase`] and lookup-only [`FrozenSourceDatabase`] owners share this exact
    /// operation. The reserved compilation root owns no record, so its spans resolve without a
    /// lookup and only through its exact empty range; every other identity resolves through its
    /// own loaded record, and an unresolvable extended row names that source as a compiler bug.
    pub(crate) fn byte_range<S: SourceSpanDatabase>(self, sources: &S) -> ResolvedByteRange {
        if self.source == SourceId::COMPILATION_ROOT {
            return self.resolve_compilation_root_range();
        }

        let source = sources.source_record_for_span(self.source);
        self.local.resolve_from_record(source, self.source)
    }

    /// Resolve the one range the reserved compilation root can resolve against the database.
    ///
    /// # Panics
    /// Panics for any root range other than the exact empty `[0, 0)`. The root owns no snapshot
    /// and no extended table, so a non-empty root span names bytes no source owns. That range is
    /// a proven-impossible misuse: a compiler invariant failure, never a silent wrong
    /// resolution.
    fn resolve_compilation_root_range(self) -> ResolvedByteRange {
        match decode_logical(self.local.logical_word()) {
            DecodedSpan::Inline {
                start: 0,
                length: 0,
            } => ResolvedByteRange::from_start_length(0, 0),
            DecodedSpan::Inline { start, length } => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "span on compilation root source identity {} resolves only the exact empty \
                 range [0, 0), not [{start}, {}); this is a compiler bug",
                self.source.index(),
                start + length
            ),
            DecodedSpan::Extended { index } => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "span on compilation root source identity {} names extended row {index}, but the \
                 root owns no extended-span table; only the exact empty range [0, 0) resolves on \
                 the root; this is a compiler bug",
                self.source.index()
            ),
        }
    }

    /// Smallest span covering both inputs.
    ///
    /// Cross-source joins are rejected rather than coerced. Capacity failures from the local
    /// join are preserved as [`SpanJoinError::Capacity`].
    pub fn join(
        self,
        other: Self,
        extended: &mut ExtendedSpanBuilder,
    ) -> Result<Self, SpanJoinError> {
        if self.source != other.source {
            return Err(SpanJoinError::DifferentSources {
                left: self.source,
                right: other.source,
            });
        }

        let local = self
            .local
            .join(other.local, extended)
            .map_err(SpanJoinError::Capacity)?;

        Ok(Self {
            source: self.source,
            local,
        })
    }

    /// Narrow an inline span to a byte range inside the authored text it covers.
    ///
    /// WHAT: offsets `byte_offset` into this span's start and returns the exact span for
    ///       `[start + byte_offset, start + byte_offset + byte_length)`.
    /// WHY: formatter-visible text pieces can only narrow their authored location in place,
    ///      without a resolver or span builder. A span stored in an extended row has no readable
    ///      start here, so this returns `None` and the caller keeps the broader authored span.
    ///
    /// `expected_parent_length` guards the byte mapping: the caller passes the byte length it
    /// believes this span covers, and a mismatch (normalised text, a decode failure or a foreign
    /// range) keeps the original span instead of pointing at the wrong bytes.
    pub fn narrow_inline(
        self,
        byte_offset: u32,
        byte_length: u32,
        expected_parent_length: u32,
    ) -> Option<Self> {
        let DecodedSpan::Inline { start, length } = decode_logical(self.local.logical_word())
        else {
            return None;
        };

        if length != expected_parent_length {
            return None;
        }

        let narrowed_end = byte_offset.checked_add(byte_length)?;
        if narrowed_end > length {
            return None;
        }

        let narrowed_start = start.checked_add(byte_offset)?;
        if !fits_inline(narrowed_start, byte_length) {
            return None;
        }

        let local = LocalSpan(store_logical(encode_inline(narrowed_start, byte_length)));
        Some(Self {
            source: self.source,
            local,
        })
    }

    /// Reject a resolver that does not claim this span's source.
    ///
    /// WHY: the span's local indexes were encoded against its own source's table; a foreign or
    /// unqualified resolver would return a row of different source bytes. This is a compiler
    /// invariant failure, not a recoverable condition.
    #[cfg(test)]
    fn reject_foreign_resolver(self, resolver: ExtendedSpanResolver<'_>) {
        match resolver.source_identity {
            Some(identity) if identity == self.source => {}
            Some(identity) => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "span from source identity {} cannot resolve through source identity {}; \
                 this is a compiler bug",
                self.source.index(),
                identity.index()
            ),
            None => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "span from source identity {} resolved through an unqualified resolver; \
                 global spans require resolver_for(source); this is a compiler bug",
                self.source.index()
            ),
        }
    }
}

impl ExtendedSpanBuilder {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// The bare resolver for this builder's own source-local work.
    pub fn resolver(&self) -> ExtendedSpanResolver<'_> {
        ExtendedSpanResolver {
            entries: Some(&self.entries),
            source_identity: None,
        }
    }

    /// Qualify a live builder's resolver for global span tests.
    #[cfg(test)]
    pub fn resolver_for(&self, source: SourceId) -> ExtendedSpanResolver<'_> {
        self.resolver().for_source(source)
    }

    pub fn freeze(self) -> ExtendedSpanTable {
        ExtendedSpanTable {
            entries: self.entries.into_boxed_slice(),
        }
    }
}

#[cfg(test)]
impl ExtendedSpanBuilder {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

// Frozen-table readers resolve through the installed source record; tests may inspect a standalone table.
impl ExtendedSpanTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn into_builder(self) -> ExtendedSpanBuilder {
        ExtendedSpanBuilder {
            entries: self.entries.into_vec(),
        }
    }
    #[cfg(feature = "data_layout_memory_probe")]
    pub(crate) fn storage_bytes(&self) -> usize {
        self.entries.len().saturating_mul(size_of::<ExtendedSpan>())
    }
    #[cfg(feature = "data_layout_memory_probe")]
    pub(crate) fn repeated_rows(&self) -> usize {
        self.entries
            .iter()
            .enumerate()
            .filter(|(index, entry)| self.entries[..*index].contains(entry))
            .count()
    }

    /// The bare resolver for this table's own source-local work.
    #[cfg(test)]
    pub fn resolver(&self) -> ExtendedSpanResolver<'_> {
        ExtendedSpanResolver {
            entries: Some(&self.entries),
            source_identity: None,
        }
    }
}

impl<'a> ExtendedSpanResolver<'a> {
    fn extended_entry(self, index: u32) -> Option<&'a ExtendedSpan> {
        self.entries?.get(index as usize)
    }

    /// Report an extended index this resolver cannot resolve.
    ///
    /// WHY: both causes are compiler bugs, but they are different bugs. An absent table means the
    /// producer never installed its builder on the loaded record, so no index could resolve. An
    /// index past an installed table means the span was encoded against a table that is not this
    /// one, whether another source's or an earlier builder for this source.
    #[cold]
    fn report_unresolvable_index(self, index: u32) -> ! {
        let source = match self.source_identity {
            Some(identity) => format!("source identity {}", identity.index()),
            None => "this source record".to_owned(),
        };

        match self.entries {
            Some(entries) => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "extended span index {index} is outside the {} extended spans of {source}; \
                 this is a compiler bug",
                entries.len()
            ),
            None => crate::compiler_bug!(
                CompilerStage::SourceLoading,
                "extended span builder for {source} was never installed; this is a compiler bug"
            ),
        }
    }

    /// Claim `source` for a resolver used in a global span test.
    ///
    /// Tests use this claim to verify that a span rejects a foreign resolver before reading
    /// its entries.
    #[cfg(test)]
    pub fn for_source(self, source: SourceId) -> Self {
        Self {
            source_identity: Some(source),
            ..self
        }
    }
}

impl ResolvedByteRange {
    fn from_start_length(start: u32, length: u32) -> Self {
        let end = start
            .checked_add(length)
            .expect("encoded span end overflowed u32; this is a compiler bug");

        Self { start, end }
    }

    pub fn start(self) -> u32 {
        self.start
    }

    pub fn end(self) -> u32 {
        self.end
    }
}

impl SpanCapacityError {
    fn end_unrepresentable(start: u32, length: u32) -> Self {
        Self {
            start,
            length,
            reason: SpanCapacityReason::EndUnrepresentable,
        }
    }

    fn table_full(start: u32, length: u32) -> Self {
        Self {
            start,
            length,
            reason: SpanCapacityReason::ExtendedTableFull,
        }
    }

    pub fn start(self) -> u32 {
        self.start
    }

    pub fn length(self) -> u32 {
        self.length
    }

    pub fn reason(self) -> SpanCapacityReason {
        self.reason
    }
}
