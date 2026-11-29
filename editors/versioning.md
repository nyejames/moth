# Editor release identities

Public editor and grammar releases follow the official [Obvious Versioning (ObVer) specification](https://nyejames.com/pages/obver):

    YYYY[-MM[-DD]].MINOR[.MICRO][-LABEL]

The UTC Gregorian date forms `MAJOR`. Use a four-digit year (`0001`–`9999`), an optional two-digit month (`01`–`12`) and an optional two-digit day valid for that month and year. A day requires a month. `MINOR` and `MICRO` use ASCII decimal digits and range from `0` to `999999`, without leading zeroes except for `0` itself. Omit `MICRO` when zero. Tools may accept an explicit `.0` micro on input but emit the canonical form.

The official release history contains only unlabelled releases. Start the first official release at `MAJOR.0` and take its major date from that release's UTC date, not an earlier build. This first release can reset the version even if it sorts below earlier labelled pre-releases. Later pre-release phases do not reset official history. Use a status label such as `beta` or `rc` for pre-releases.

A breaking public change requires a new `MAJOR` with both counters reset to zero. The new major must sort above all earlier official majors and match its first official release's UTC date at the chosen precision. Add the current month or day only when needed to distinguish a new major. Do not return to year precision after a month-qualified major in the same year or introduce another major on the same fully qualified UTC day.

A major can stay in use across years. Compatible features increment `MINOR` by one and reset `MICRO`. Fix-only compatible releases increment `MICRO` by one. Older major and minor lines can receive compatible releases after newer lines ship. Increment from the latest official release in the line receiving the update. Publishing a changed source revision as an official release requires a new numeric version.

A label starts with an ASCII lowercase letter and uses only ASCII lowercase letters, digits and single underscores between non-empty parts. ObVer reserves no label names. Labelled builds can use a numeric version with or without a corresponding official release. They neither reserve that number nor advance official history. Every published full build identifier must be unique and immutable within the project.

Compare parsed year, month, day, minor and micro in that order, treating absent month, day and micro as zero. Neither labels nor publication order affect numeric precedence. Exact selection matches the full parsed identifier, including the presence or absence of a label, and fails if that build does not exist. Equal numeric versions do not imply compatible builds. ObVer defines neither version ranges nor compatibility-based selection.

Use [`obver_parser`](https://github.com/nyejames/obver_parser) for future Rust consumers that need to parse, format or compare build identifiers. It checks individual identifiers, not release history, compatibility or build availability. Checking release rules also needs publication dates, prior official releases and the changes to the public contract. Do not add the parser to syntax tooling.

Use SemVer for internal Rust crates and their dependency constraints, and for npm, editor manifests and Tree-sitter metadata where required. A registry version neither orders ObVer releases nor selects an ObVer build. When a release consumer needs it, use a manifest to map the full canonical ObVer identifier and exact source revision to grammar ABI, syntax compatibility and per-package registry versions. Keep registry upgrades valid without assuming the mapping is reversible from the registry version alone.

Development manifests use unpublished SemVer placeholders. They do not declare a public ObVer release or select a release date. Choose publication identities and build any mapping or release tooling at the release milestone. Keep editor and compiler syntax compatibility separate from Rust crate versions.
