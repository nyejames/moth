//! The closed set of file representations one path expression can request.
//!
//! Lexical syntax, Stage 0 loading and AST lowering all read these values, so a representation is
//! chosen once from authored source and never inferred from a file kind or a receiving type.

/// One representation of a selected file.
///
/// The order is canonical and follows the optional fields of the predefined `File` type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum FileView {
    Url,
    Content,
    Utf8,
    Bytes,
}

impl FileView {
    pub(crate) const ALL: [Self; 4] = [Self::Url, Self::Content, Self::Utf8, Self::Bytes];

    /// The literal selector name. Selector names are contextual and never enter a scope.
    pub(crate) const fn selector_name(self) -> &'static str {
        match self {
            Self::Url => "Url",
            Self::Content => "Content",
            Self::Utf8 => "Utf8",
            Self::Bytes => "Bytes",
        }
    }

    pub(crate) fn from_selector_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|view| view.selector_name() == name)
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A set of requested representations, independent of authored order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct FileViewSet(u8);

impl FileViewSet {
    pub(crate) const fn single(view: FileView) -> Self {
        Self(view.bit())
    }

    pub(crate) const fn contains(self, view: FileView) -> bool {
        self.0 & view.bit() != 0
    }

    /// Add one representation and report whether it was new.
    pub(crate) fn insert(&mut self, view: FileView) -> bool {
        let is_new = !self.contains(view);
        self.0 |= view.bit();
        is_new
    }
}

/// The extension of a `*.ext` name, which selects every direct child with that extension.
///
/// Only a pattern can contain `*`, because no other path component accepts it.
pub(crate) fn wildcard_extension(name: &str) -> Option<&str> {
    name.strip_prefix("*.")
        .filter(|extension| !extension.is_empty())
}

/// What one selected file evaluates to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FileSelection {
    /// One representation as its own value. A path without a selector is `Direct(Url)`.
    Direct(FileView),
    /// `File(...)`: metadata with the requested representations.
    Record(FileViewSet),
}

impl FileSelection {
    pub(crate) const fn views(self) -> FileViewSet {
        match self {
            Self::Direct(view) => FileViewSet::single(view),
            Self::Record(views) => views,
        }
    }
}
