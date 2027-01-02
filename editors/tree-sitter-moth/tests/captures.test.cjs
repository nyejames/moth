const assert = require("node:assert/strict");
const { readFileSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const test = require("node:test");
const { parserFixture, queriedByteRanges } = require("./tree-sitter.cjs");

function captureRanges(fixture, text, status = 0, query = "queries/highlights.scm") {
    const source = Buffer.from(text);
    fixture.write(source);
    const parsed = fixture.run("parse", "--quiet", fixture.sourcePath);
    assert.equal(parsed.status, status, parsed.stdout + parsed.stderr);
    return queriedByteRanges(fixture, source, query).map(({ name, start, end }) => [name, start, end]);
}

function namedRange(source, role, spelling, from = 0) {
    const start = source.indexOf(spelling, from);
    assert.notEqual(start, -1, `Fixture is missing ${spelling}`);
    return [role, start, start + Buffer.byteLength(spelling)];
}

test("MON operators and comments exclude surrounding trivia", (t) => {
    const text = 'λ²\u00a0= 1,\r\nitems = ["🦋 ->" --comment\r\n -> 2],\rnext\u0085=\n3,\rblank = [->]';
    const captures = captureRanges(parserFixture(t, "mon"), text)
        .filter(([role]) => role === "operator" || role === "comment");
    assert.deepEqual(captures, [
        ["operator", 6, 7],
        ["operator", 18, 19],
        ["comment", 31, 40],
        ["operator", 43, 45],
        ["operator", 56, 57],
        ["operator", 67, 68],
        ["operator", 70, 72],
    ]);
});

test("map arrows keep callable, assignment, minus and literal boundaries in Moth and MTF", (t) => {
    const construction = '[from scores [String -> I32] = [->]]' +
        '[[-1\r\n-> -- note\r\n-2], [1 - 2]]' +
        '[key(name = "Priya") -> Player(score = 10)]' +
        '["quoted -> arrow"][$raw:text -> arrow]';
    const cases = [
        ["moth", 'make { callback {value I32 -> I32} -> [String\r\n->\r\nI32]:\n    return [->]\n}\n' +
            `example = [:${construction}]`, [
            ["->", "I32 ->"], ["->", "} ->"], ["->", "->\r\nI32"], ["->", "->]\n"], ["=", "= [:"],
        ]],
        ["mtf", construction, []],
    ];
    for (const [language, text, prefix] of cases) {
        const source = Buffer.from(text);
        const expected = [...prefix,
            ["->", "-> I32]"], ["=", "= [->]]"], ["->", "->]]"], ["->", "-> -- note"], ["-", "- 2"],
            ["=", '= "Priya"'], ["->", "-> Player"], ["=", "= 10"],
        ].map(([spelling, context]) => namedRange(source, "operator", spelling, source.indexOf(context)));
        assert.deepEqual(captureRanges(parserFixture(t, language), text).filter(([role]) => role === "operator"), expected, language);
    }
});

test("map entries in source and templates reject broken arrow boundaries", (t) => {
    const cases = [
        "[1-> 2]", "[1 ->2]", "[1 - > 2]", "[1 ->-- note\n2]",
        "[1 -> 2 -> 3]", "[-> 1]", "[1 ->]", "[->,]",
    ];
    for (const language of ["moth", "mtf"]) {
        const fixture = parserFixture(t, language);
        for (const entry of cases) {
            fixture.write(Buffer.from(language === "moth" ? `scores = ${entry}` : entry));
            const parsed = fixture.run("parse", "--quiet", fixture.sourcePath);
            assert.equal(parsed.status, 1, `${language}: ${JSON.stringify(entry)}\n${parsed.stdout}${parsed.stderr}`);
        }
    }
});

test("numeric and quoted literal captures use original UTF-8 ranges", (t) => {
    const cases = [
        ["moth", "letter = '🦋'\r\nlabel = \"é\\n\"\rvalue = -2.5e+3", [
            ["character", "'🦋'"],
            ["string.escape", "\\n"],
            ["number.float", "-2.5e+3"],
        ]],
        ["mon", 'value = -42,\r\ntext = "one\r\ntwo\rthree\\u{1F98B}\\t", missing = none', [
            ["number", "-42"],
            ["string", '"one\r\ntwo\rthree\\u{1F98B}\\t"'],
            ["string.escape", "\\u{1F98B}"],
            ["string.escape", "\\t"],
            ["constant.builtin", "none"],
        ]],
    ];
    for (const [language, text, expected] of cases) {
        const source = Buffer.from(text);
        const roles = new Set(expected.map(([role]) => role));
        const captures = captureRanges(parserFixture(t, language), text).filter(([role]) => roles.has(role));
        assert.deepEqual(captures, expected.map(([role, spelling]) => namedRange(source, role, spelling)), language);
    }
});

test("escaped Char delimiters keep later case arms and literals in their own byte ranges", (t) => {
    const text = readFileSync(join(__dirname, "../../tests/fixtures/character-arms.moth"), "utf8");
    const source = Buffer.from(text);
    const slash = String.raw`'\\'`;
    const apostrophe = String.raw`'\''`;
    const firstCase = source.indexOf("case ch is");
    const nextCase = source.indexOf("case ch is", firstCase + 1);
    const armRanges = (literal, result, escape) => {
        const start = source.indexOf(`case ch is ${literal}:`);
        return [
            namedRange(source, "keyword.conditional", "case", start),
            namedRange(source, "character", literal, start),
            ...(escape ? [namedRange(source, "string.escape", escape, start)] : []),
            namedRange(source, "punctuation.special", ":", start),
            namedRange(source, "keyword.conditional", "then", start),
            namedRange(source, "string", result, start),
        ];
    };
    const otherwise = source.indexOf("else:");
    const expected = [
        ...armRanges(slash, '"Café 🦋"', String.raw`\\`),
        ...armRanges(apostrophe, '"apostrophe"', String.raw`\'`),
        ...armRanges("'🦋'", '"butterfly"'),
        namedRange(source, "keyword.conditional", "else", otherwise),
        namedRange(source, "punctuation.special", ":", otherwise),
        namedRange(source, "keyword.conditional", "then", otherwise),
        namedRange(source, "string", '"other"', otherwise),
        namedRange(source, "character", "'é'"),
        namedRange(source, "character", String.raw`'\n'`),
        namedRange(source, "string.escape", String.raw`\n`),
    ];
    const fixture = parserFixture(t, "moth");
    const roles = new Set(expected.map(([role]) => role));
    const rangesAfter = (input, status, start) => captureRanges(fixture, input, status)
        .filter(([role, , end]) => roles.has(role) && end > start);
    assert.deepEqual(rangesAfter(text, 0, firstCase), expected);

    // Recovery may style the bad arm differently, but it must not paint over
    // the next arm's keyword, operands or separator.
    const suffix = expected.filter(([, start]) => start >= nextCase);
    for (const malformed of [String.raw`'\q'`, String.raw`'\'`]) {
        const shift = Buffer.byteLength(malformed) - Buffer.byteLength(slash);
        assert.deepEqual(rangesAfter(text.replace(slash, malformed), 1, nextCase + shift),
            suffix.map(([role, start, end]) => [role, start + shift, end + shift]), malformed);
    }
});

test("recovery does not highlight an unquoted escape as string syntax", (t) => {
    const captures = captureRanges(parserFixture(t, "mon"), String.raw`bad = [\n, \u{41}, true], next = false`, 1);
    assert.deepEqual(captures.filter(([role]) => role === "string.escape"), []);
    assert.ok(captures.some(([role, start, end]) => role === "property" && start === 26 && end === 30));
});

test("MON field labels, qualifiers and variants have separate syntax roles", (t) => {
    const text = "μέγεθος = Size(width = 1280), previous = Window::Opened, state = ::Ready, widget = Widget::Progress\u00a0(value = 0.4)";
    const source = Buffer.from(text);
    const roles = new Set(["property", "type", "constructor", "constant.enum", "variable", "function.call"]);
    const expected = [
        ["property", "μέγεθος"],
        ["constructor", "Size"],
        ["property", "width"],
        ["property", "previous"],
        ["type", "Window"],
        ["constant.enum", "Opened"],
        ["property", "state"],
        ["constant.enum", "Ready"],
        ["property", "widget"],
        ["type", "Widget"],
        ["constructor", "Progress"],
        ["property", "value"],
    ];
    const captures = captureRanges(parserFixture(t, "mon"), text);
    assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling]) => namedRange(source, role, spelling)));
    const delimiters = captures.filter(([role]) => role.startsWith("punctuation."));
    assert.deepEqual(delimiters, Array.from(text.matchAll(/::|[,()]/g), ({ 0: spelling, index }) => {
        const start = Buffer.byteLength(text.slice(0, index));
        return [spelling === "(" || spelling === ")" ? "punctuation.bracket" : "punctuation.delimiter", start, start + spelling.length];
    }));
});

test("Moth binding names and type annotations use original UTF-8 ranges", (t) => {
    const text = "échelle I32 = 1\r\nétape Étape = échelle\n" +
        "version #= 2\r\nlimite #I32 = 3\r\nmodifiable ~I32 = 4\r\ncourant ~= 5";
    const source = Buffer.from(text);
    const roles = new Set(["variable", "type.builtin", "type", "constant"]);
    const expected = [
        ["variable", "échelle"],
        ["type.builtin", "I32"],
        ["variable", "étape"],
        ["type", "Étape"],
        ["variable", "échelle", source.indexOf("étape")],
        ["constant", "version"],
        ["constant", "limite"],
        ["type.builtin", "I32", source.indexOf("limite")],
        ["variable", "modifiable"],
        ["type.builtin", "I32", source.indexOf("modifiable")],
        ["variable", "courant"],
    ];
    const captures = captureRanges(parserFixture(t, "moth"), text);
    assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling, from]) => namedRange(source, role, spelling, from)));
});

test("mixed source gives declarations, parameters and methods distinct authored roles", (t) => {
    const fixture = readFileSync(join(__dirname, "../../tests/fixtures/source-structure.moth"), "utf8");
    const text = (fixture + "\nContentCard as Card of String\nStatus = (: Waiting, Ready)\n").replaceAll("\n", "\r\n");
    const source = Buffer.from(text);
    const roles = new Set([
        "keyword.import", "keyword.type", "type.definition", "type.parameter",
        "function.method", "function.method.call", "constant.builtin",
    ]);
    const expected = [
        ["keyword.import", "as", "as drawing"],
        ["keyword.import", "as", "as project_values"],
        ["function.method", "display", "display {This"],
        ["type.definition", "Label", "Label ="],
        ["constant.builtin", "none", "none)"],
        ["type.definition", "Item", "Item ="],
        ["type.definition", "Card", "Card of"],
        ["keyword.type", "of", "of Item"],
        ["type.parameter", "Item", "of Item"],
        ["function.method", "display", "display {\r\n"],
        ["function.method.call", "display", "display(fallback"],
        ["constant.builtin", "none", "return none"],
        ["type.definition", "Number", "Number ="],
        ["constant.builtin", "NUMERIC", "Number = NUMERIC"],
        ["type.definition", "ContentCard", "ContentCard as"],
        ["keyword.type", "as", "as Card"],
        ["keyword.type", "of", "of String"],
        ["type.definition", "Status", "Status ="],
    ];
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)),
        expected.map(([role, spelling, context]) => namedRange(source, role, spelling, source.indexOf(context))));
});

test("private fields and facade method selections have exact authored roles", (t) => {
    const text = [
        "$export",
        "Compteur = (_état I32, : Active, Retired)",
        "$export -- API 🦋",
        "Compteur.count, -- next selection",
        "    Compteur.reset",
        "count {this Compteur -> I32:",
        "    return this._état",
        "}",
        "reset {this ~Compteur:",
        "    if this is Active |~_état as état| { ~état = 0 }",
        "    if this is |_état as ancien| { use(ancien) }",
        "}",
        "$export",
        "make_counter { -> Compteur:",
        "    return Compteur::Active(_état = 4)",
        "}",
    ].join("\r\n");
    const source = Buffer.from(text);
    const ranges = captureRanges(parserFixture(t, "moth"), text);
    const roles = new Set([
        "keyword.directive", "type.definition", "type", "property",
        "function.method", "function.method.call", "variable.member", "variable.parameter",
    ]);
    const expected = [
        ["keyword.directive", "$export"],
        ["type.definition", "Compteur"],
        ["property", "_état"],
        ["keyword.directive", "$export", "$export -- API"],
        ["type", "Compteur", "Compteur.count"],
        ["function.method", "count", ".count"],
        ["type", "Compteur", "Compteur.reset"],
        ["function.method", "reset", ".reset"],
        ["function.method", "count", "count {this"],
        ["type", "Compteur", "this Compteur"],
        ["variable.member", "_état", "this._état"],
        ["function.method", "reset", "reset {this"],
        ["type", "Compteur", "this ~Compteur"],
        ["property", "_état", "|~_état"],
        ["variable.parameter", "état", "as état"],
        ["property", "_état", "|_état"],
        ["variable.parameter", "ancien", "as ancien"],
        ["keyword.directive", "$export", "$export\r\nmake_counter"],
        ["type", "Compteur", "-> Compteur"],
        ["type", "Compteur", "Compteur::Active"],
        ["property", "_état", "Active(_état"],
    ];
    assert.deepEqual(ranges.filter(([role]) => roles.has(role)), expected.map(([role, spelling, context]) =>
        namedRange(source, role, spelling, context && source.indexOf(context))));
    const selections = source.indexOf("Compteur.count");
    const countDefinition = source.indexOf("count {this");
    assert.deepEqual(ranges.filter(([role, start]) =>
        role === "punctuation.delimiter" && start >= selections && start < countDefinition), [
        namedRange(source, "punctuation.delimiter", ".", selections),
        namedRange(source, "punctuation.delimiter", ",", selections),
        namedRange(source, "punctuation.delimiter", ".", source.indexOf("Compteur.reset")),
    ]);
});

test("facade method selections require bare export and complete pairs", (t) => {
    const fixture = parserFixture(t, "moth");
    for (const text of [
        "Counter.count",
        "$export @public\nCounter.count",
        "$fast_math $export\nCounter.count",
        "$export\n\nCounter.count",
        "$export\nCounter.count,",
        "$export\nCounter.count\n, Counter.reset",
        "$export\nCounter.count, Counter\n.reset",
        "$export\nCounter.count, Counter.\nreset",
        "$export\nCounter.count, Counter.return",
        "$export\nreturn.count",
        "$export\nCounter.count, Counter.reset()",
        "$export\nCounter.count as total",
        "$export\nCounter.*",
    ]) {
        fixture.write(Buffer.from(text));
        const parsed = fixture.run("parse", "--quiet", fixture.sourcePath);
        assert.equal(parsed.status, 1, `${JSON.stringify(text)}\n${parsed.stdout}${parsed.stderr}`);
    }
    for (const invalid of ["return🦋.count", "Counter.return🦋"]) {
        const ranges = captureRanges(fixture, `$export\n${invalid}`, 1);
        assert.deepEqual(ranges.filter(([role]) => role === "function.method"), []);
    }
    const send = captureRanges(fixture, "$export\nCounter.count - 1 >> channel");
    assert.deepEqual(send.filter(([role]) => role === "function.method"), []);
    const valid = "$export\nCounter.returned, returné.count";
    const ranges = captureRanges(fixture, valid);
    const source = Buffer.from(valid);
    assert.deepEqual(ranges.filter(([role]) => role === "function.method"), [
        namedRange(source, "function.method", "returned"),
        namedRange(source, "function.method", "count"),
    ]);
});

test("common-only private captures retain field and binding roles in case and template heads", (t) => {
    for (const [language, text] of [
        ["moth", "if item {\n    case |~_count as current|: ~current = 0\n}"],
        ["mtf", "[if item is |_count as current|:[current]]"],
    ]) {
        const ranges = captureRanges(parserFixture(t, language), text);
        const source = Buffer.from(text);
        assert.deepEqual(ranges.filter(([role]) => role === "property" || role === "variable.parameter"), [
            namedRange(source, "property", "_count"),
            namedRange(source, "variable.parameter", "current"),
        ]);
    }
});

test("generic captures distinguish exact family limits from unresolved names and ordinary bindings", (t) => {
    const text = `étape = 1
Element = {}
A = { -- empty }
}
ANY = {show {This}}
Item = DISPLAY_TEXT
Number = NUMERIC
Whole = INTEGER
Signed = SIGNED_INTEGER
Real = FLOAT
Amount = DEC
Wide = INT_16_PLUS
Wider = INT_32_PLUS
Precise = FLOAT_32_PLUS
Longer = NUMERICExtra
unicode = NUMERIC帳
lower = numeric
legacy = DECIMAL
decimal = Decimal
count = 1
other = count
type = other
_type = other
Type = ()
TYPE = {value I32}
render {left DISPLAY_TEXT, right DISPLAY_TEXT -> String: return left.display()}`;
    const source = Buffer.from(text);
    const roles = new Set(["constant.builtin", "keyword.type", "type.definition", "type", "type.trait", "variable"]);
    const expected = [
        ["variable", "étape"],
        ["type.definition", "Element"],
        ["type.definition", "A"],
        ["type.trait", "ANY"],
        ["variable", "Item"],
        ["variable", "DISPLAY_TEXT", "= DISPLAY_TEXT"],
        ["type.definition", "Number"],
        ["constant.builtin", "NUMERIC"],
        ["type.definition", "Whole"],
        ["constant.builtin", "INTEGER"],
        ["type.definition", "Signed"],
        ["constant.builtin", "SIGNED_INTEGER"],
        ["type.definition", "Real"],
        ["constant.builtin", "FLOAT"],
        ["type.definition", "Amount"],
        ["constant.builtin", "DEC"],
        ["type.definition", "Wide"],
        ["constant.builtin", "INT_16_PLUS"],
        ["type.definition", "Wider"],
        ["constant.builtin", "INT_32_PLUS"],
        ["type.definition", "Precise"],
        ["constant.builtin", "FLOAT_32_PLUS"],
        ["variable", "Longer"],
        ["variable", "NUMERICExtra"],
        ["variable", "unicode"],
        ["variable", "NUMERIC帳"],
        ["variable", "lower"],
        ["variable", "numeric"],
        ["variable", "legacy"],
        ["variable", "DECIMAL"],
        ["variable", "decimal"],
        ["variable", "Decimal"],
        ["variable", "count"],
        ["variable", "other"],
        ["variable", "count", "= count"],
        ["variable", "type"],
        ["variable", "other", "type = other"],
        ["variable", "_type"],
        ["variable", "other", "_type = other"],
        ["type.definition", "Type"],
        ["type.trait", "TYPE"],
        ["type", "DISPLAY_TEXT", "left DISPLAY_TEXT"],
        ["type", "DISPLAY_TEXT", "right DISPLAY_TEXT"],
        ["variable", "left", "return left"],
    ];
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)),
        expected.map(([role, spelling, context = spelling]) => namedRange(source, role, spelling, source.indexOf(context))));
});

test("Moth and MTF capture head comments once and do not highlight their contents as live syntax", (t) => {
    const commentText = "-- discard [$raw:secret] tail";
    const body = `avant é[${commentText}][$raw:après]`;
    const roles = new Set(["string", "keyword.directive", "comment"]);

    for (const [language, text] of [["moth", `message = [:${body}]`], ["mtf", body]]) {
        const fixture = parserFixture(t, language);
        const source = Buffer.from(text);
        const comment = namedRange(source, "comment", commentText);
        const captures = captureRanges(fixture, text);
        assert.deepEqual(captures.filter(([role]) => roles.has(role)), [
            namedRange(source, "string", "avant é"),
            comment,
            namedRange(source, "keyword.directive", "$raw", comment[2]),
            namedRange(source, "string", "après"),
        ], language);
    }
});

test("shared source captures distinguish calls, operators, named arguments and paths", (t) => {
    const expression = 'panel.badge(1\u00a0+\u00a02, icon = @docs/"my file.md", label = @web/forms title)';
    const roles = new Set(["function.method.call", "module", "operator", "property", "string.special.path", "variable.member"]);
    const cases = [
        ["moth", `café #= ${expression}`, [["operator", "#="]]],
        ["mtf", `café @docs/other.svg [${expression}]`, []],
    ];
    for (const [language, text, leading] of cases) {
        const source = Buffer.from(text);
        const expected = [
            ...leading,
            ["variable.member", "badge"],
            ["function.method.call", "badge"],
            ["operator", "+"],
            ["property", "icon"],
            ["operator", "="],
            ["string.special.path", '@docs/"my file.md"'],
            ["property", "label"],
            ["operator", "="],
            ["module", "@web/forms"],
        ];
        const captures = captureRanges(parserFixture(t, language), text);
        let searchStart = 0;
        assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling]) => {
            const range = namedRange(source, role, spelling, searchStart);
            searchStart = range[1];
            return range;
        }), language);
    }
});

test("template references have exact UTF-8 ranges without displacing specific roles", (t) => {
    const text = [
        '[$html:<p data-theme="pré[thème]fix" title="[(couleur)]" data-sum="[échelle + écart]" ' +
            'data-member="[palette.ton]" data-call="[appel(thème, nuance = teinte)]" ' +
            'data-read="[@project couleur]" data-qualified-call="[@project appel(thème)]" ' +
            'data-negative="[-décalage]">🦋</p>]',
        "[-- note\ncaption] [primary, secondary]",
        "[call(alpha, beta, gamma)] [call(alpha, 1, beta, 2, gamma)]",
        "[cast température] [copy réserve] [~stock] [option?] [gauche + droite?]",
        "[if étalon + témoin: x] [if choix?: x] [borne * intervalle + marge] [facultatif? + rayon]",
        "[(libellé = contenu)] [clef -> donnée]",
        "[if présence: x] [if possibilité is |capture|: x]",
        "[loop début to fin by pas: x] [loop série: x]",
        "[réf: body] [left, suivant: body] [$html, contenu_html: body]",
        "[$css couleurs: body] [$code langage: listing] [in entrée: body] [from emplacement = défaut]",
        "[if from gardien: body] [loop from lignes [String] |élément|: body]",
    ].join("\r\n");
    const source = Buffer.from(text);
    const roles = new Set(["variable", "variable.member", "variable.parameter", "function.call", "property", "module.builtin", "label"]);
    const expected = [
        ["variable", "thème", "pré["],
        ["variable", "couleur", "[("],
        ["variable", "échelle"],
        ["variable", "écart"],
        ["variable", "palette"],
        ["variable.member", "ton", "palette."],
        ["function.call", "appel", "data-call"],
        ["variable", "thème", "appel("],
        ["property", "nuance"],
        ["variable", "teinte"],
        ["module.builtin", "@project", "data-read"],
        ["variable", "couleur", "data-read"],
        ["module.builtin", "@project", "data-qualified-call"],
        ["variable", "appel", "data-qualified-call"],
        ["function.call", "appel", "data-qualified-call"],
        ["variable", "thème", "data-qualified-call"],
        ["variable", "décalage"],
        ["variable", "caption"],
        ["variable", "primary"],
        ["variable", "secondary"],
        ["function.call", "call", "[call(alpha, beta"],
        ["variable", "alpha"],
        ["variable", "beta"],
        ["variable", "gamma"],
        ["function.call", "call", "[call(alpha, 1"],
        ["variable", "alpha", "[call(alpha, 1"],
        ["variable", "beta", "[call(alpha, 1"],
        ["variable", "gamma", "[call(alpha, 1"],
        ...["température", "réserve", "stock", "option", "gauche", "droite", "étalon", "témoin", "choix",
            "borne", "intervalle", "marge", "facultatif", "rayon"].map(name => ["variable", name]),
        ["property", "libellé"],
        ...["contenu", "clef", "donnée", "présence", "possibilité"].map(name => ["variable", name]),
        ["variable.parameter", "capture"],
        ...["début", "fin", "pas", "série"].map(name => ["variable", name]),
        ...["réf", "left", "suivant", "contenu_html", "couleurs", "langage"].map(name => ["variable", name]),
        ["label", "entrée"],
        ["label", "emplacement"],
        ["variable", "défaut"],
        ["label", "gardien"],
        ["label", "lignes"],
        ["variable.parameter", "élément"],
    ];
    assert.deepEqual(captureRanges(parserFixture(t, "mtf"), text).filter(([role]) => roles.has(role)),
        expected.map(([role, spelling, context]) => namedRange(source, role, spelling, source.indexOf(context ?? spelling))));
});

test("source value slots keep binding, parameter, field and receiver roles distinct", (t) => {
    const text = [
        "teinte #= 1",
        "Palette = (ton I32 = teinte)",
        "peindre { this Palette, thème I32 = teinte -> I32 :",
        "    couleur = thème",
        "    nuancier ~= couleur",
        "    ~nuancier = couleur",
        "    écrire(thème, nuance = this.ton)",
        "    option_seule?",
        "    return couleur",
        "    premier, second = couple",
        "    repos = protège catch then secours",
        "    réglage = étalon + 1 catch then repli",
        "    branche = if actif then retenu else autre",
        "    variante = if choix is Etat::Pret then valeur else réserve",
        "    return if entrée {",
        "        case Ouvert if seuil + marge: then vue",
        "        case Vide if facultatif?: then vide",
        "        case Pret if disponible: then sélection",
        "        else: then défaut",
        "    }",
        "}",
        "profil #= couleur",
        "profil_suivant #= base + 1",
        "profil_courant ~= niveau?",
        "affichage = @project thème",
    ].join("\r\n");
    const source = Buffer.from(text);
    const roles = new Set([
        "variable", "variable.parameter", "variable.builtin", "variable.member", "constant",
        "type.definition", "type", "property", "function.method", "function.call", "module.builtin",
    ]);
    const expected = [
        ["constant", "teinte"],
        ["type.definition", "Palette"],
        ["property", "ton"],
        ["variable", "teinte", "ton I32"],
        ["function.method", "peindre"],
        ["variable.builtin", "this"],
        ["type", "Palette", "this Palette"],
        ["variable.parameter", "thème"],
        ["variable", "teinte", "thème I32"],
        ["variable", "couleur"],
        ["variable", "thème", "couleur ="],
        ["variable", "nuancier"],
        ["variable", "couleur", "nuancier ~="],
        ["variable", "nuancier", "~nuancier"],
        ["variable", "couleur", "~nuancier"],
        ["function.call", "écrire"],
        ["variable", "thème", "écrire("],
        ["property", "nuance"],
        ["variable", "this", "nuance ="],
        ["variable.builtin", "this", "nuance ="],
        ["variable.member", "ton", "this."],
        ["variable", "option_seule"],
        ["variable", "couleur", "return"],
        ...["premier", "second", "couple", "repos", "protège", "secours", "réglage", "étalon", "repli", "branche",
            "actif", "retenu", "autre", "variante", "choix"].map(name => ["variable", name]),
        ["type", "Etat"],
        ...["valeur", "réserve", "entrée", "seuil", "marge", "vue", "facultatif", "vide", "disponible", "sélection",
            "défaut"].map(name => ["variable", name]),
        ["constant", "profil"],
        ["variable", "couleur", "profil #="],
        ["constant", "profil_suivant"],
        ["variable", "base"],
        ["variable", "profil_courant"],
        ["variable", "niveau"],
        ["variable", "affichage"],
        ["module.builtin", "@project"],
        ["variable", "thème", "@project"],
    ];
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)),
        expected.map(([role, spelling, context]) => namedRange(source, role, spelling, source.indexOf(context ?? spelling))));
});

test("MTF qualified variant captures require a non-reserved source word", (t) => {
    const text = "[Event::case] [Event::as] [Event::I32] [Event::caseé] [Event::asé] [Event::I32é] [Event::Case]";
    const source = Buffer.from(text);
    const captures = captureRanges(parserFixture(t, "mtf"), text, 1)
        .filter(([role]) => role === "constant.enum");
    assert.deepEqual(captures, ["caseé", "asé", "I32é", "Case"]
        .map((spelling) => namedRange(source, "constant.enum", spelling)));
});

test("String is a source variant name and still a builtin text annotation", (t) => {
    const moth = "$config\nlabel #String?\nvalue = Event::String\n";
    const source = Buffer.from(moth);
    const roles = new Set(["type.builtin", "constant.enum"]);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), moth).filter(([role]) => roles.has(role)), [
        namedRange(source, "type.builtin", "String"),
        namedRange(source, "constant.enum", "String", source.indexOf("Event::")),
    ]);

    const mtf = "[Event::String] [Event::Stringé]";
    const template = Buffer.from(mtf);
    assert.deepEqual(captureRanges(parserFixture(t, "mtf"), mtf).filter(([role]) => roles.has(role)), [
        namedRange(template, "constant.enum", "String"),
        namedRange(template, "constant.enum", "Stringé"),
    ]);
});

test("assert and project captures distinguish exact spellings and contexts", (t) => {
    const roles = new Set(["function.call", "function.builtin", "function.method.call", "module", "module.builtin"]);
    const moth = [
        "@project as racine",
        "@projected as projection",
        'assert(true, "Café 🦋")',
        "assertλ(true)",
        "appel = @project draw()",
        'appel_assigne = invoke("🦋", assert(true))',
        "racine.assert(true)",
    ].join("\r\n");
    const mtf = "Café 🦋 [assert(true)][@project draw()][@projected draw()]";
    const cases = [
        ["moth", moth, [
            ["module.builtin", "@project"],
            ["module", "racine"],
            ["module", "@projected"],
            ["module", "projection", "as projection"],
            ["function.call", "assert"],
            ["function.builtin", "assert"],
            ["function.call", "assertλ"],
            ["module.builtin", "@project", "appel ="],
            ["function.call", "draw"],
            ["function.call", "invoke"],
            ["function.call", "assert", "invoke("],
            ["function.method.call", "assert", "racine.assert"],
        ]],
        ["mtf", mtf, [
            ["function.call", "assert"],
            ["module.builtin", "@project"],
            ["function.call", "draw"],
            ["module", "@projected"],
            ["function.call", "draw", "@projected"],
        ]],
    ];
    for (const [language, text, expected] of cases) {
        const source = Buffer.from(text);
        assert.deepEqual(captureRanges(parserFixture(t, language), text).filter(([role]) => roles.has(role)),
            expected.map(([role, name, context]) =>
                namedRange(source, role, name, context && namedRange(source, role, context)[1])), language);
    }
});

test("only exact this is a builtin receiver name and operand", (t) => {
    const text = "present { this Widget, thisé Widget -> Widget :\r\n" +
        '    output("🦋", this.title, thisé.title)\r\n' +
        "    sample = [: this thisé]\r\n" +
        "    ~this.refresh()\r\n" +
        "    return this\r\n}";
    const source = Buffer.from(text);
    const roles = new Set(["variable.builtin", "variable.parameter"]);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)), [
        namedRange(source, "variable.builtin", "this"),
        namedRange(source, "variable.parameter", "thisé"),
        namedRange(source, "variable.builtin", "this", source.indexOf("this.title")),
        namedRange(source, "variable.builtin", "this", source.indexOf("~this")),
        namedRange(source, "variable.builtin", "this", source.indexOf("return this")),
    ]);
});

test("source errors capture only visible invalid names and annotation markers", (t) => {
    const text = [
        "@math one as case",
        "@math into🦋",
        "$fast_math",
        "",
        "next #I32 = 1",
        "$config 10",
        "after_config = true",
        "$export @forms @second",
        "after_export = true",
        "$config",
        "bad🦋name #I32?",
        "after = true",
    ].join("\r\n");
    const source = Buffer.from(text);
    const captures = captureRanges(parserFixture(t, "moth"), text, 1);
    assert.deepEqual(captures.filter(([role]) => role === "error"), [
        ["case"], ["into"], ["$fast_math"],
        ["$config"], ["$export"], ["bad🦋name"],
    ].map(([spelling, context]) => namedRange(source, "error", spelling, context && source.indexOf(context))));
    const healthy = ["after_config", "after_export", "after"]
        .map((spelling) => namedRange(source, "variable", spelling, spelling === "after" ? source.indexOf("after =") : 0));
    assert.deepEqual(captures.filter(([role, start]) => role === "variable" && start >= healthy[0][1]), healthy);
});

test("comparison operators capture the words and leave line comments separate", (t) => {
    const text = "result = entrée is -- comment\r\nnot sortie\r\nif maybe is |valeur| {}";
    const source = Buffer.from(text);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text)
        .filter(([role]) => role === "operator" || role === "comment"), [
        namedRange(source, "operator", "="),
        namedRange(source, "operator", "is"),
        namedRange(source, "comment", "-- comment"),
        namedRange(source, "operator", "not"),
        namedRange(source, "operator", "is", source.indexOf("if maybe")),
    ]);
});

test("producing branches distinguish bare equality and explicit cases with arm colons", (t) => {
    const text = [
        "compare { left String?, right String? -> String :",
        '    return if left is right then "yes" else "no"',
        "}",
        "describe { event WindowEvent -> String :",
        "    return if event {",
        '        case Opened if allowed([: 🦋]): then "open"',
        '        else: then "other"',
        "    }",
        "}",
    ].join("\r\n");
    const source = Buffer.from(text);
    const roles = new Set(["constant.enum", "operator"]);
    const condition = source.indexOf("if left is right");
    const branch = source.indexOf('then "yes"');
    const match = source.indexOf("if event {");
    const captures = captureRanges(parserFixture(t, "moth"), text);
    assert.deepEqual(captures
        .filter(([role, start]) => roles.has(role) && ((start >= condition && start < branch) || start >= match)), [
        namedRange(source, "operator", "is", condition),
        namedRange(source, "constant.enum", "Opened"),
    ]);
    const keywordsAndColons = new Set(["keyword.conditional", "keyword.return", "punctuation.delimiter", "punctuation.special"]);
    assert.deepEqual(captures
        .filter(([role]) => keywordsAndColons.has(role)), [
        namedRange(source, "punctuation.delimiter", ","),
        namedRange(source, "punctuation.delimiter", ":", source.indexOf("String :")),
        namedRange(source, "keyword.return", "return", source.indexOf("    return")),
        namedRange(source, "keyword.conditional", "if", condition),
        namedRange(source, "keyword.conditional", "then", branch),
        namedRange(source, "keyword.conditional", "else", branch),
        namedRange(source, "punctuation.delimiter", ":", source.indexOf("String :", source.indexOf("describe"))),
        namedRange(source, "keyword.return", "return", source.indexOf("describe")),
        namedRange(source, "keyword.conditional", "if", match),
        namedRange(source, "keyword.conditional", "case", match),
        namedRange(source, "keyword.conditional", "if", source.indexOf("if allowed")),
        namedRange(source, "punctuation.delimiter", ":", source.indexOf("[: 🦋]")),
        namedRange(source, "punctuation.special", ":", source.indexOf("): then")),
        namedRange(source, "keyword.conditional", "then", match),
        namedRange(source, "keyword.conditional", "else", match),
        namedRange(source, "punctuation.special", ":", source.indexOf("else:")),
        namedRange(source, "keyword.conditional", "then", source.indexOf("else:")),
    ]);
});

test("region placement, loop control and recovery use contextual keyword ranges", (t) => {
    const text = [
        "prepare { caption String -> I32, Error! :",
        "    $region résumé",
        "    {",
        "        into_name String into résumé = copy caption",
        "        count I32 = cast into_name catch then 0",
        "        loop 0 through count by 2 |index| {",
        "            if index is 0 { continue }",
        "            break",
        "        }",
        "        return count",
        "    }",
        "    return! failure",
        "}",
    ].join("\r\n");
    const source = Buffer.from(text);
    const roles = new Set(["keyword", "keyword.conditional", "keyword.directive", "keyword.exception", "keyword.repeat", "keyword.return", "label"]);
    const placement = source.indexOf("into résumé");
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)), [
        namedRange(source, "keyword.directive", "$region"),
        namedRange(source, "label", "résumé"),
        namedRange(source, "keyword", "into", placement),
        namedRange(source, "label", "résumé", placement),
        namedRange(source, "keyword", "copy"),
        namedRange(source, "keyword", "cast"),
        namedRange(source, "keyword.exception", "catch"),
        namedRange(source, "keyword.exception", "then"),
        namedRange(source, "keyword.repeat", "loop"),
        namedRange(source, "keyword.repeat", "through", source.indexOf("through count")),
        namedRange(source, "keyword.repeat", "by"),
        namedRange(source, "keyword.conditional", "if"),
        namedRange(source, "keyword.repeat", "continue"),
        namedRange(source, "keyword.repeat", "break"),
        namedRange(source, "keyword.return", "return", source.indexOf("return count")),
        namedRange(source, "keyword.return", "return!"),
    ]);
});

test("signatures capture only authored braces, separators and return markers", (t) => {
    const text = "arrêt { -> ! : }\r\n" +
        "mettre { pair Pair of A\u00a0, B, valeur I32 -> String , I32 : }";
    const source = Buffer.from(text);
    const typed = source.indexOf("mettre");
    const firstComma = source.indexOf(",", typed);
    const secondComma = source.indexOf(",", firstComma + 1);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text)
        .filter(([role]) => role === "operator" || role === "punctuation.bracket" || role === "punctuation.delimiter"), [
        namedRange(source, "punctuation.bracket", "{"),
        namedRange(source, "operator", "->"),
        namedRange(source, "operator", "!"),
        namedRange(source, "punctuation.delimiter", ":"),
        namedRange(source, "punctuation.bracket", "}"),
        namedRange(source, "punctuation.bracket", "{", typed),
        namedRange(source, "punctuation.delimiter", ",", firstComma),
        namedRange(source, "punctuation.delimiter", ",", secondComma),
        namedRange(source, "operator", "->", typed),
        namedRange(source, "punctuation.delimiter", ",", secondComma + 1),
        namedRange(source, "punctuation.delimiter", ":", typed),
        namedRange(source, "punctuation.bracket", "}", typed),
    ]);
});

test("live bodies retain whitespace and exact delimiter spans on both source roots", (t) => {
    const before = " \t\r\n-- body \\`{};🦋\r";
    const after = "\n \t";
    const body = `[:${before}[name]${after}]`;
    for (const [language, prefix] of [["moth", "café = "], ["mtf", "café "]]) {
        const fixture = parserFixture(t, language);
        const text = prefix + body;
        const bytes = Buffer.from(text);
        const query = `${fixture.sourcePath}.scm`;
        writeFileSync(query, `
(construction open: "[" @open close: "]" @close)
(construction separator: ":" @separator)
(template_body (template_text) @text)
`);
        const child = bytes.indexOf("[name]");
        assert.deepEqual(captureRanges(fixture, text, 0, query), [
            namedRange(bytes, "open", "["),
            namedRange(bytes, "separator", ":"),
            namedRange(bytes, "text", before),
            namedRange(bytes, "open", "[", child),
            namedRange(bytes, "close", "]", child),
            namedRange(bytes, "text", after, child),
            namedRange(bytes, "close", "]", bytes.length - 1),
        ], language);
        assert.deepEqual(captureRanges(fixture, text).filter(([role]) => role === "string" || role === "comment" || role === "variable"), [
            language === "mtf" ? namedRange(bytes, "string", prefix) : namedRange(bytes, "variable", "café"),
            namedRange(bytes, "string", before),
            namedRange(bytes, "variable", "name", child),
            namedRange(bytes, "string", after, child),
        ], language);
    }
});

test("an incomplete interpolation cannot colour a recovered HTML tag name", (t) => {
    const fixture = parserFixture(t, "mtf");
    const source = "[still]\n[$html:<footer>[keep]</footer>]";
    const broken = source.replace("[keep]", "[keep");
    const variables = (text, status) => captureRanges(fixture, text, status).filter(([name]) => name === "variable");
    assert.deepEqual(variables(broken, 1), [namedRange(Buffer.from(broken), "variable", "still")]);
    assert.deepEqual(variables(source, 0), [
        namedRange(Buffer.from(source), "variable", "still"),
        namedRange(Buffer.from(source), "variable", "keep"),
    ]);
});

test("grouped reads and arguments require an authored closing parenthesis", (t) => {
    const fixture = parserFixture(t, "mtf");
    const variables = (text, status) => captureRanges(fixture, text, status).filter(([name]) => name === "variable");
    for (const [incomplete, complete, name] of [
        ["[(theme]", "[(theme)]", "theme"],
        ["[call(thème]", "[call(thème)]", "thème"],
    ]) {
        assert.deepEqual(variables(incomplete, 1), []);
        assert.deepEqual(variables(complete, 0), [namedRange(Buffer.from(complete), "variable", name)]);
    }
});

test("$escape_html captures its directive and leaves its text and interpolation separate", (t) => {
    const fixture = readFileSync(join(__dirname, "../../tests/fixtures/mixed-templates.mtf"), "utf8").replaceAll("\n", "\r\n");
    const body = '<b>"café" & [name]</b>';
    const text = `${fixture}[$escape_html:${body}]`;
    const source = Buffer.from(text);
    const start = Buffer.byteLength(fixture);
    const roles = new Set(["keyword.directive", "string", "variable"]);
    assert.deepEqual(captureRanges(parserFixture(t, "mtf"), text)
        .filter(([role, offset]) => offset >= start && roles.has(role)), [
        namedRange(source, "keyword.directive", "$escape_html", start),
        namedRange(source, "string", '<b>"café" & ', start),
        namedRange(source, "variable", "name", start),
        namedRange(source, "string", "</b>", start),
    ]);
});

test("head-local operands, targets and balanced modes have independent ranges", (t) => {
    const listing = ' let letters = "[é]"; -- [literal]\r\n';
    const comment = "-- old [command] ";
    const text = "cartão = [:[->][]" +
        `[codeblock, in resumo, $code language:${listing}][${comment}]` +
        '[$html, if from present:<b>[from label = "Default"]</b>]' +
        '[loop from linhas [String] |item|:[item]]]';
    const bytes = Buffer.from(text);
    const fixture = parserFixture(t, "moth");
    const query = `${fixture.sourcePath}.scm`;
    writeFileSync(query, `
(construction head: "->" @empty_map)
(construction body: (listing_body) @listing)
(comment) @comment
(construction_head formatter: (code_directive operand: (_) @language))
(slot_read default: (_) @default)
(slot_source type: (_) @source_type)
`);
    assert.deepEqual(captureRanges(fixture, text, 0, query), [
        namedRange(bytes, "empty_map", "->", bytes.indexOf("[->]")),
        namedRange(bytes, "language", "language"),
        namedRange(bytes, "listing", listing),
        namedRange(bytes, "comment", comment),
        namedRange(bytes, "default", '"Default"'),
        namedRange(bytes, "source_type", "[String]"),
    ]);
    const roles = new Set([
        "keyword", "keyword.conditional", "keyword.directive", "keyword.repeat", "label", "comment", "type.builtin",
    ]);
    assert.deepEqual(captureRanges(fixture, text).filter(([role]) => roles.has(role)), [
        namedRange(bytes, "keyword", "in", bytes.indexOf("in resumo")),
        namedRange(bytes, "label", "resumo"),
        namedRange(bytes, "keyword.directive", "$code"),
        namedRange(bytes, "comment", comment),
        namedRange(bytes, "keyword.directive", "$html"),
        namedRange(bytes, "keyword.conditional", "if", bytes.indexOf("if from")),
        namedRange(bytes, "keyword", "from", bytes.indexOf("from present")),
        namedRange(bytes, "label", "present"),
        namedRange(bytes, "keyword", "from", bytes.indexOf("from label")),
        namedRange(bytes, "label", "label", bytes.indexOf("label =")),
        namedRange(bytes, "keyword.repeat", "loop"),
        namedRange(bytes, "keyword.repeat", "from", bytes.indexOf("from linhas")),
        namedRange(bytes, "label", "linhas"),
        namedRange(bytes, "type.builtin", "String"),
    ]);
});

test("formatted slot loops keep formatter, body and ordinary element type captures in both roots", (t) => {
    const text = [
        '[$html, loop from rows [String] |cell|:<td>[cell]</td>]',
        '[$code "moth", loop from [[4 I32]] |row|:42]',
        '[loop from [I32?] |value|:[value]]',
    ].join("\n");
    const bytes = Buffer.from(text);
    const roles = new Set([
        "keyword.directive", "keyword.repeat", "label", "variable.parameter", "type.builtin",
    ]);
    for (const language of ["moth", "mtf"]) {
        const fixture = parserFixture(t, language);
        assert.deepEqual(captureRanges(fixture, text).filter(([role]) => roles.has(role)), [
            namedRange(bytes, "keyword.directive", "$html"),
            namedRange(bytes, "keyword.repeat", "loop"),
            namedRange(bytes, "keyword.repeat", "from"),
            namedRange(bytes, "label", "rows"),
            namedRange(bytes, "type.builtin", "String"),
            namedRange(bytes, "variable.parameter", "cell"),
            namedRange(bytes, "keyword.directive", "$code"),
            namedRange(bytes, "keyword.repeat", "loop", bytes.indexOf("$code")),
            namedRange(bytes, "keyword.repeat", "from", bytes.indexOf("$code")),
            namedRange(bytes, "type.builtin", "I32", bytes.indexOf("[[4 I32]]")),
            namedRange(bytes, "variable.parameter", "row", bytes.indexOf("|row|")),
            namedRange(bytes, "keyword.repeat", "loop", bytes.indexOf("[loop from [I32?]")),
            namedRange(bytes, "keyword.repeat", "from", bytes.indexOf("[loop from [I32?]")),
            namedRange(bytes, "type.builtin", "I32", bytes.indexOf("[I32?]")),
            namedRange(bytes, "variable.parameter", "value"),
        ], language);

        const query = `${fixture.sourcePath}.scm`;
        writeFileSync(query, `
(construction body: (listing_body) @listing)
(construction_head formatter: (code_directive operand: (_) @language))
(construction_head formatter: (formatter_directive) @formatter)
(slot_source type: (_) @source_type)
`);
        assert.deepEqual(captureRanges(fixture, text, 0, query), [
            namedRange(bytes, "formatter", "$html"),
            namedRange(bytes, "source_type", "[String]"),
            namedRange(bytes, "language", '"moth"'),
            namedRange(bytes, "source_type", "[[4 I32]]"),
            namedRange(bytes, "listing", "42"),
            namedRange(bytes, "source_type", "[I32?]"),
        ], language);
    }
});

test("typed slot reads, predicates and whole inserts keep key, type, test and capture roles in both roots", (t) => {
    const text = [
        "[:[from title String? = shown]",
        "[from Title]",
        "[from, Title]",
        "[from node html.Page]",
        "[from box Boxed of I32]",
        "[if from ready is true:a]",
        "[if from on Flag is none:b]",
        "[if from label String? is |text|:c]",
        "[in slot, given]",
        "[in other, first: d]]",
    ].join("\n");
    const bytes = Buffer.from(text);
    const at = (role, spelling, line) => namedRange(bytes, role, spelling, bytes.indexOf(line));
    const expected = [
        ["[from title", ["keyword", "from"], ["label", "title"], ["type.builtin", "String"], ["operator", "?"],
            ["operator", "="], ["variable", "shown"]],
        ["[from Title]", ["keyword", "from"], ["label", "Title"]],
        ["[from, Title]", ["keyword", "from"], ["type", "Title"]],
        ["[from node", ["keyword", "from"], ["label", "node"], ["module", "html"], ["type", "Page"]],
        ["[from box", ["keyword", "from"], ["label", "box"], ["type", "Boxed"], ["keyword.type", "of"], ["type.builtin", "I32"]],
        ["[if from ready", ["keyword.conditional", "if"], ["keyword", "from"], ["label", "ready"], ["operator", "is"], ["boolean", "true"]],
        ["[if from on", ["keyword.conditional", "if"], ["keyword", "from"], ["label", "on"], ["type", "Flag"],
            ["operator", "is"], ["constant.builtin", "none"]],
        ["[if from label", ["keyword.conditional", "if"], ["keyword", "from"], ["label", "label"], ["type.builtin", "String"],
            ["operator", "?"], ["operator", "is"], ["variable.parameter", "text"]],
        ["[in slot", ["keyword", "in"], ["label", "slot"], ["variable", "given"]],
        ["[in other", ["keyword", "in"], ["label", "other"], ["variable", "first"]],
    ].flatMap(([line, ...roles]) => roles.map(([role, spelling]) => at(role, spelling, line)));
    for (const language of ["moth", "mtf"]) {
        const fixture = parserFixture(t, language);
        assert.deepEqual(captureRanges(fixture, text)
            .filter(([role]) => !/^(?:string$|punctuation\.|_)/.test(role)), expected, language);

        const query = `${fixture.sourcePath}.scm`;
        writeFileSync(query, `
(slot_read type: (_) @type)
(slot_guard type: (_) @type)
(slot_guard test: (_) @test)
(slot_guard name: (_) @capture)
(construction_head (slot_insert) value: (_) @argument)
`);
        assert.deepEqual(captureRanges(fixture, text, 0, query), [
            at("type", "String?", "[from title"),
            at("type", "Title", "[from, Title]"),
            at("type", "html.Page", "[from node"),
            at("type", "Boxed of I32", "[from box"),
            at("test", "true", "[if from ready"),
            at("type", "Flag", "[if from on"),
            at("test", "none", "[if from on"),
            at("type", "String?", "[if from label"),
            at("capture", "text", "[if from label"),
            at("argument", "given", "[in slot"),
        ], language);
    }
});

test("documentation the compiler rejects is an error through its closing bracket", (t) => {
    const text = "y = f(\r\n    --[: one\r\n    two]\r\n    1)\nx = [f(\n    --[note] rest\n    1)]";
    const bytes = Buffer.from(text);
    const roles = new Set(["comment", "comment.documentation", "error", "string"]);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)), [
        namedRange(bytes, "error", "--[: one\r\n    two]"),
        namedRange(bytes, "comment", "--[note] rest"),
    ]);
});

test("documentation marks only its dashes and leaves other dashes to line comments", (t) => {
    const text = '--[:Olá -- text\r\n] --[after\r\nintro = 1 --[beside\r--[$raw: literal ]\nnotes = 2\n-- [spaced';
    const bytes = Buffer.from(text);
    const roles = new Set(["comment", "comment.documentation", "keyword.directive", "string"]);
    const documentation = from => namedRange(bytes, "comment.documentation", "--", bytes.indexOf(from));
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text).filter(([role]) => roles.has(role)), [
        documentation("--[:"),
        namedRange(bytes, "string", "Olá -- text\r\n"),
        namedRange(bytes, "comment", "--[after"),
        namedRange(bytes, "comment", "--[beside"),
        documentation("--[$raw"),
        namedRange(bytes, "keyword.directive", "$raw"),
        namedRange(bytes, "string", " literal "),
        namedRange(bytes, "comment", "-- [spaced"),
    ]);
});

test("callable, trait, statement and dangling constraints use exact roles", (t) => {
    const valid = [
        "must NOT_FAIL",
        "work()",
        "foo {must NOT_FAIL: return}",
        "take {cb {must NOT_FAIL}, fn {x I32 -> I32} into this:",
        "    apply({must NOT_FAIL: assert(true)})",
        "}",
        "SAFE_LABEL = {",
        "    must NOT_USE_FAST_MATH,",
        "    caption String,",
        "    display {must NOT_FAIL, This -> String},",
        "}",
    ].join("\r\n");
    const validBytes = Buffer.from(valid);
    const validCaps = captureRanges(parserFixture(t, "moth"), valid);
    const mustRanges = validCaps.filter(([role, start, end]) =>
        role === "keyword" && validBytes.subarray(start, end).toString() === "must");
    assert.deepEqual(mustRanges, [
        "must NOT_FAIL\r\n", "foo {", "take {", "apply({", "SAFE_LABEL", "display {",
    ].map(context => namedRange(validBytes, "keyword", "must", validBytes.indexOf(context))));
    assert.deepEqual(validCaps.filter(([role]) => role === "property" || role === "function.method"), [
        namedRange(validBytes, "property", "caption"),
        namedRange(validBytes, "function.method", "display"),
    ]);
    assert.deepEqual(validCaps.filter(([role]) => role === "function.builtin"), [
        namedRange(validBytes, "function.builtin", "assert"),
    ]);
    assert.deepEqual(validCaps.filter(([role]) => role === "label"), [
        namedRange(validBytes, "label", "this", validBytes.indexOf("into this")),
    ]);

    const dangling = "must NOT_FAIL\r\n\r\nnext = true";
    const danglingBytes = Buffer.from(dangling);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), dangling)
        .filter(([role]) => role === "error"), [
        namedRange(danglingBytes, "error", "must"),
    ]);

    const errored = "must NOT_FAIL, work()";
    const erroredBytes = Buffer.from(errored);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), errored, 1)
        .filter(([role]) => role === "error"), [
        namedRange(erroredBytes, "error", "must"),
    ]);
});

test("exclusive captures, bare loop, inferred variants and slot loop by step have exact ranges", (t) => {
    const moth = [
        "direction Direction = ::North",
        'status Status = ::Failed(message = "offline")',
        "if item is |~amount| { ~amount = 1 }",
        "if item {",
        "    case |~count|: ~count = 1",
        "}",
        "if event {",
        "    case Failed |~code as err|: ~err = 500",
        "}",
        "if {",
        "    case enabled: accept()",
        "    case this: accept()",
        "    else: ignore()",
        "}",
        "loop { break }",
        "rows = [loop from [String] by 2 |item, index|:[index]=[item];]",
        "[if event is Message |~text, serial|:[text]]",
    ].join("\r\n");
    const mothBytes = Buffer.from(moth);
    const mothCaps = captureRanges(parserFixture(t, "moth"), moth);
    assert.deepEqual(mothCaps.filter(([role]) => role === "constant.enum"), [
        namedRange(mothBytes, "constant.enum", "North"),
        namedRange(mothBytes, "constant.enum", "Failed", mothBytes.indexOf("case Failed")),
        namedRange(mothBytes, "constant.enum", "Message"),
    ]);
    assert.deepEqual(mothCaps.filter(([role]) => role === "constructor"), [
        namedRange(mothBytes, "constructor", "Failed", mothBytes.indexOf("::Failed")),
    ]);
    assert.deepEqual(mothCaps.filter(([role, start, end]) =>
        role === "variable" && mothBytes.subarray(start, end).toString() === "enabled"), [
        namedRange(mothBytes, "variable", "enabled"),
    ]);
    assert.deepEqual(mothCaps.filter(([role]) => role === "variable.builtin"), [
        namedRange(mothBytes, "variable.builtin", "this"),
    ]);
    assert.deepEqual(mothCaps.filter(([role, start, end]) =>
        role === "operator" && mothBytes.subarray(start, end).toString() === "~"), [
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("|~amount|")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("~amount = 1")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("|~count|")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("~count = 1")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("|~code")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("~err = 500")),
        namedRange(mothBytes, "operator", "~", mothBytes.indexOf("|~text")),
    ]);
    assert.deepEqual(mothCaps.filter(([role]) => role === "keyword.repeat"), [
        namedRange(mothBytes, "keyword.repeat", "loop", mothBytes.indexOf("loop {")),
        namedRange(mothBytes, "keyword.repeat", "break"),
        namedRange(mothBytes, "keyword.repeat", "loop", mothBytes.indexOf("[loop from")),
        namedRange(mothBytes, "keyword.repeat", "from", mothBytes.indexOf("[loop from")),
        namedRange(mothBytes, "keyword.repeat", "by", mothBytes.indexOf("by 2")),
    ]);

    const mtf = '[loop from [String] by 2 |item, index|:[index]=[item];]\r\n[if event is Message |~text, serial|:[text]]\r\n[::Ready]';
    const mtfBytes = Buffer.from(mtf);
    const mtfCaps = captureRanges(parserFixture(t, "mtf"), mtf);
    assert.deepEqual(mtfCaps.filter(([role]) => role === "keyword.repeat"), [
        namedRange(mtfBytes, "keyword.repeat", "loop"),
        namedRange(mtfBytes, "keyword.repeat", "from"),
        namedRange(mtfBytes, "keyword.repeat", "by"),
    ]);
    assert.deepEqual(mtfCaps.filter(([role]) => role === "constant.enum"), [
        namedRange(mtfBytes, "constant.enum", "Message"),
        namedRange(mtfBytes, "constant.enum", "Ready"),
    ]);
    assert.deepEqual(mtfCaps.filter(([role, start, end]) =>
        role === "punctuation.delimiter" && mtfBytes.subarray(start, end).toString() === "::"), [
        namedRange(mtfBytes, "punctuation.delimiter", "::"),
    ]);
    assert.deepEqual(mtfCaps.filter(([role, start, end]) =>
        role === "operator" && mtfBytes.subarray(start, end).toString() === "~"), [
        namedRange(mtfBytes, "operator", "~", mtfBytes.indexOf("|~text")),
    ]);
});
