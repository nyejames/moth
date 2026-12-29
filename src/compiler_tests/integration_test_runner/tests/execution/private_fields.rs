//! Private field access and private type leaks through directory and selected-file builds.

use super::{EntryFixture, FileKind, expect_diagnosed};
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use std::fs;

const PROVIDER: &str = "\
$export
Parcel = (id I32 = 1, _amount I32 = 4, _enabled Bool = true)

$export
Shipment = (_policy I32 = 1 : Waiting, Moving = (_load I32 = 4))

$export
Badge = (: Visible, Sealed = (_seal I32 = 5))

$export
Frame = (settings = (limits = (_capacity I32 = 6)))

Item = {}
$export
Packet of Item = (item Item, _stamp I32 = 7)

$export
reading #= (public_value = 8, _sample = 9)

$export
layout #= (_card = [:<b>[from]</b>])

$export
specimen #= Parcel()

$export
make_parcel { -> Parcel: return Parcel() }

$export
make_shipment { -> Shipment: return Shipment::Moving() }

$export
make_packet { -> Packet of I32: return Packet(9) }
";

const STATE_DECLARATION: &str = "State = (value I32)\n\n";
const STATE_PREDICATE_WRAPPER: &str =
    "render #String = [:[if from item State? is |state|:ready]]\n";

const PRIVATE_FIELD: &str = "invalid_field_access.private_field";
const PRIVATE_CONSTRUCTOR: &str = "invalid_field_access.private_constructor";
const NEEDS_ALIAS: &str = "invalid_field_access.private_capture_needs_alias";

#[test]
fn private_field_projections_reject_foreign_access_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let imports = "@provider Parcel, Packet as ImportedPacket, make_parcel, make_packet, make_shipment, specimen, layout\n";
    for (source, field) in [
        ("item = make_parcel()\nleak = item.^_amount\n", "_amount"),
        ("cargo = make_shipment()\nleak = cargo.^_load\n", "_load"),
        ("item ~= make_parcel()\n~item.^_amount = 8\n", "_amount"),
        ("item ~= make_parcel()\nalias ~= item.^_amount\n", "_amount"),
        (
            "item = make_parcel()\nleak = copy item.^_amount\n",
            "_amount",
        ),
        (
            "clear {target ~I32: ~target = 0}\nitem ~= make_parcel()\nclear(~item.^_amount)\n",
            "_amount",
        ),
        // Call-shaped lookup must reject a private field before checking whether it is callable.
        ("item = make_parcel()\nleak = item.^_amount()\n", "_amount"),
        (
            "invoke {reader {-> I32} -> I32: return reader()}\n\
             item = make_parcel()\nleak = invoke({: return item.^_amount})\n",
            "_amount",
        ),
        (
            "item = make_parcel()\ntext String = [:units=[item.^_amount]]\n",
            "_amount",
        ),
        ("leak #String = [layout.^_card:preview]\n", "_card"),
        ("leak = layout.^_card()\n", "_card"),
        (
            "wrapper #String = [:[loop from [Parcel] |row|:[row.^_amount]]]\n",
            "_amount",
        ),
        (
            "wrapper #String = [:[loop from [Parcel] |row|:[if row.^_enabled:+]]]\n",
            "_enabled",
        ),
        (
            "peek #{-> I32: return specimen.^_amount}\nleak #= peek()\n",
            "_amount",
        ),
        ("unit = make_packet()\nleak = unit.^_stamp\n", "_stamp"),
        (
            "Item = {}\n\
             peek {packet ImportedPacket of Item -> I32: return packet.^_stamp}\n\
             leak = peek(make_packet())\n",
            "_stamp",
        ),
    ] {
        assert_private_field_error(
            imports,
            source,
            field,
            "provider/@mod.moth",
            field,
            PRIVATE_FIELD,
        );
    }
}

#[test]
fn dot_calls_still_reject_structural_template_receivers() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (source, reason) in [
        (
            "value = ([:<b>[from]</b>]).bogus()\n",
            "invalid_template_structure.open_head_wrapper_not_applied",
        ),
        (
            "layout #= (fill = [in title:Draft])\nif false { count = layout.bogus() }\n",
            "invalid_template_structure.helper_outside_wrapper_slot",
        ),
    ] {
        let fixture = EntryFixture::new(source, true);
        let reports = expect_diagnosed(fixture.build_result(&[]));
        let (report, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(diagnostic.reason_key(), Some(reason), "{source}");
        if let Some(offset) = source.find("layout.bogus") {
            let site = DiagnosticRenderContext::for_report(report)
                .site_position(diagnostic.primary_site())
                .unwrap();
            assert_eq!(
                site.byte_range,
                offset as u32..(offset + "layout".len()) as u32
            );
        }
    }
}

#[test]
fn unknown_members_only_suggest_accessible_fields() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "@provider make_parcel\nitem = make_parcel()\nleak = item._amoun\n",
            directory_entry,
        );
        let provider = fixture.directory.path().join("src/provider");
        fs::create_dir(&provider).unwrap();
        fs::write(provider.join("@mod.moth"), PROVIDER).unwrap();
        let reports = expect_diagnosed(fixture.build_result(&[]));
        let (report, view) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(
            view.reason_key(),
            Some("invalid_field_access.unknown_member")
        );
        let [only_candidate] = view.string_ids() else {
            panic!("only the public field should be suggested");
        };
        assert_eq!(report.context().strings().resolve(*only_candidate), "id");
    }
}

#[test]
fn equality_checks_complete_storage_but_only_names_accessible_fields() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let comparison = "same { left Parcel, right Parcel -> Bool: return left is right }\n";
    for shape in [
        "(_history [HiddenState])",
        "(: Empty, Saved = (_history [HiddenState]))",
    ] {
        let model = format!("HiddenState = (id I32)\n$export\nParcel = {shape}\n");
        for directory_entry in [true, false] {
            for owner in [true, false] {
                let source = if owner {
                    "@provider Parcel\n".to_owned()
                } else {
                    format!("@provider Parcel\n{comparison}")
                };
                let fixture = EntryFixture::new(&source, directory_entry);
                let provider = fixture.directory.path().join("src/provider");
                fs::create_dir(&provider).unwrap();
                let body = if owner { comparison } else { "" };
                fs::write(provider.join("@mod.moth"), format!("{model}{body}")).unwrap();
                let reports = expect_diagnosed(fixture.build_result(&[]));
                let (report, view) = reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .next()
                    .unwrap();
                let message = super::terse::format_terse_diagnostic_view(
                    view,
                    DiagnosticRenderContext::for_report(report),
                );
                if owner {
                    assert_eq!(
                        view.reason_key(),
                        Some("incompatible_choice_comparison.payload_equality_not_supported")
                    );
                    assert!(message.contains("_history"), "{message}");
                } else {
                    assert_eq!(
                        view.reason_key(),
                        Some(
                            "incompatible_choice_comparison.private_storage_equality_not_supported"
                        )
                    );
                    assert!(message.contains("private field"), "{message}");
                    assert!(
                        !message.contains("_history") && !message.contains("HiddenState"),
                        "{message}"
                    );
                }
            }
        }
    }
}

#[test]
fn private_field_captures_check_ownership_before_binding_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let imports = "@provider make_parcel, make_shipment\n";
    for (source, field) in [
        (
            "item ~= make_parcel()\nif item is |~^_amount as amount| { ~amount = 8 }\n",
            "_amount",
        ),
        (
            "cargo = make_shipment()\nif cargo {\n    case Moving |^_load as load| if load is 4:\n        assert(true)\n    else:\n}\n",
            "_load",
        ),
        (
            "cargo = make_shipment()\nloop cargo is Moving |^_load| { break }\n",
            "_load",
        ),
        (
            "cargo = make_shipment()\ntext String = [:[if cargo is Moving |^_load as load|:units=[load]]]\n",
            "_load",
        ),
    ] {
        assert_private_field_error(
            imports,
            source,
            field,
            "provider/@mod.moth",
            field,
            PRIVATE_FIELD,
        );
    }

    for (capture, field) in [
        ("if local is |^_amount| { assert(true) }\n", "_amount"),
        ("loop local is Active |~^_load| { break }\n", "_load"),
    ] {
        assert_private_field_error(
            "Local = (_amount I32 = 4 : Active = (_load I32 = 5))\nlocal ~= Local::Active()\n",
            capture,
            field,
            "@entry.moth",
            field,
            NEEDS_ALIAS,
        );
    }
}

#[test]
fn private_field_constructors_check_effective_fields_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let imports = "@provider Parcel, Shipment, Badge, Frame, Packet as ImportedPacket\n";
    for (source, token, field) in [
        ("item = ^Parcel()\n", "Parcel", "_amount"),
        ("item = ^Parcel(2, 3, true)\n", "Parcel", "_amount"),
        // Check privacy before ordinary argument routing can reject the unknown label.
        ("item = ^Parcel(id = 2, unknown = 3)\n", "Parcel", "_amount"),
        ("item #= ^Parcel()\n", "Parcel", "_amount"),
        ("cargo = Shipment::^Waiting()\n", "Waiting", "_policy"),
        ("badge Badge = ::^Sealed()\n", "Sealed", "_seal"),
        (
            "frame = Frame(settings = (limits = ^()))\n",
            "(",
            "_capacity",
        ),
        (
            "unit ImportedPacket of I32 = ^ImportedPacket(9)\n",
            "ImportedPacket",
            "_stamp",
        ),
    ] {
        assert_private_field_error(
            imports,
            source,
            token,
            "provider/@mod.moth",
            field,
            PRIVATE_CONSTRUCTOR,
        );
    }
}

#[test]
fn private_field_imported_twice_keeps_its_original_const_site_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let imports = "@provider reading as direct\n@provider as archive\n\
                   archived #= archive.reading\nfirst #= direct.public_value\nsecond #= archived.public_value\n";
    for source in [
        "leak #= direct.^_sample\n",
        "leak #= archived.^_sample\n",
        "leak #= @provider reading.^_sample\n",
    ] {
        assert_private_field_error(
            imports,
            source,
            "_sample",
            "provider/@mod.moth",
            "_sample",
            PRIVATE_FIELD,
        );
    }
    assert_private_field_error(
        "@relay snapshot\n",
        "leak #= snapshot.^_sample\n",
        "_sample",
        "relay/provider/@mod.moth",
        "_sample",
        PRIVATE_FIELD,
    );
}

#[test]
fn exported_fields_reject_the_first_public_type_leak_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for source in [
        // The first field wins over a leak inside a later inline declaration.
        "$export\nExported = (^leak State, nested = (later State))\n",
        "$export\nExported = (_storage [State], ^leak [State])\n",
        "$export\nExported = (^leak [State], _storage [State])\n",
        "$export\nExported = (_storage = (hidden State), child = (: Empty, Full = (^leak State)))\n",
        "$export\nExported = (^leak [String -> [State?]])\n",
        "Item = {}\n$export\nBox of Item = (item Item)\n$export\nExported = (^leak Box of State)\n",
    ] {
        assert_public_type_leak(source, "leak", "MOTH-RULE-0082");
    }
}

#[test]
fn non_field_exports_reject_private_type_leaks_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (source, token, code) in [
        // Stored callbacks are deferred before public-surface validation. The supported
        // callback parameter below must still reject a private result.
        (
            "$export\nExported = (^leak {-> State})\n",
            "leak",
            "MOTH-DEFERRED-0001",
        ),
        (
            "$export\nreading #= (_storage = (hidden = State(1)), child = (^leak = State(2)))\n",
            "leak",
            "MOTH-RULE-0082",
        ),
        (
            "$export\n^Exported as State\n",
            "Exported",
            "MOTH-RULE-0082",
        ),
        (
            "$export\n^read {\n    -> State\n:\n    return State(1)\n}\n",
            "read",
            "MOTH-RULE-0082",
        ),
        (
            "$export\nshow {\n    ^read {must NOT_FAIL, -> State} -> I32\n:\n    return read().value\n}\n",
            "read",
            "MOTH-RULE-0082",
        ),
        (
            "$export\nVISIBLE = {\n    ^value State,\n}\n",
            "value",
            "MOTH-RULE-0071",
        ),
    ] {
        assert_public_type_leak(source, token, code);
    }
}

#[test]
fn public_template_contracts_reject_private_types_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (template, fields) in [
        (
            STATE_PREDICATE_WRAPPER,
            "wrapper = render, later = State(3)",
        ),
        (
            STATE_PREDICATE_WRAPPER,
            "_wrapper = render, _seed = State(3), child = (wrapper = render)",
        ),
        (
            "render #String = [:[loop from rows [State] |row|:ready]]\n",
            "_seed = State(3), child = (wrapper = render)",
        ),
        // Applying a source can leave the loop contract in the pattern but remove its receiver.
        (
            "items #String = [loop from [State] |row|:<i style=\"[from style]\">ready</i>]\n\
             render #String = [items:[State(3)][in style:[from style]]]\n",
            "child = (wrapper = render), _seed = State(3)",
        ),
        (
            "render #= [in item, State(3)]\n",
            "child = (feed = render), _seed = State(3)",
        ),
    ] {
        let source = format!("{STATE_DECLARATION}{template}\n$export\nsettings #= ({fields})\n");
        let template_start = source
            .find("render #")
            .expect("stored template declaration") as u32;
        let template_end = (STATE_DECLARATION.len() + template.trim_end().len()) as u32;
        for directory_entry in [true, false] {
            let fixture = EntryFixture::new("@provider as published\n", directory_entry);
            let provider = fixture.root_source.with_file_name("provider");
            fs::create_dir(&provider).expect("create the exporting module");
            fs::write(provider.join("@mod.moth"), &source).expect("write the public surface");

            let reports = expect_diagnosed(fixture.build_result(&[]));
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (report, diagnostic) = errors.next().expect("expected a template type leak");
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0082", "{source}");
            assert!(errors.next().is_none(), "unexpected cascades: {source}");

            let render = DiagnosticRenderContext::for_report(report);
            let primary = render
                .site_position(diagnostic.primary_site())
                .expect("retain the template contract's source site");
            assert!(
                primary
                    .host_path
                    .is_some_and(|path| path.ends_with("src/provider/@mod.moth")),
                "{source}"
            );
            assert!(
                primary.byte_range.start >= template_start
                    && primary.byte_range.end <= template_end,
                "expected a site on the stored template: {source}"
            );
        }
    }
}

#[test]
fn earlier_ordinary_field_leak_wins_over_a_later_template_contract_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = format!(
        "{STATE_PREDICATE_WRAPPER}\n$export\nsettings #= (^later = State(3), wrapper = render)\n"
    );
    assert_public_type_leak(&source, "later", "MOTH-RULE-0082");
}

#[test]
fn template_slot_type_named_by_reexported_alias_works_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (alias, source_type, receiver, argument, imports) in [
        ("Alias", "State", "[Alias]", "[Alias]", ""),
        ("Rows", "[State]", "[State]", "Rows", "@child State\n"),
    ] {
        for directory_entry in [true, false] {
            let entry =
                format!("@relay {alias}, wrapper\nrows #{argument} = []\n[wrapper:[rows]]\n");
            let fixture = EntryFixture::new(&entry, directory_entry);
            let relay = fixture.root_source.with_file_name("relay");
            let child = relay.join("child");
            fs::create_dir_all(&child).expect("create the relay and origin modules");
            fs::write(
                child.join("@mod.moth"),
                format!("$export\n{STATE_DECLARATION}$export\n{alias} as {source_type}\n"),
            )
            .expect("publish the nominal type and its alias");
            fs::write(
            relay.join("@mod.moth"),
            format!("{imports}$export\n@child {alias}\n\n\
             $export\nwrapper #String = [:<p>rows:[loop from {receiver} |row|:[row.value]]done</p>]\n"),
        )
        .expect("publish the alias and a wrapper without re-exporting the nominal binding");

            let built = fixture.build(&[]);
            let html = built
                .project
                .output_files
                .iter()
                .find_map(|output| match output.file_kind() {
                    FileKind::Html(html) => Some(html),
                    _ => None,
                })
                .expect("the entry must emit an HTML page");
            assert!(html.contains("<p>rows:done</p>"), "{html}");
        }
    }
}

#[test]
fn private_template_contract_stays_usable_in_its_owner_in_both_build_modes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = format!(
        "{STATE_DECLARATION}{STATE_PREDICATE_WRAPPER}\n\
         $export\nsettings #= (caption = \"visible\", _hidden = (wrapper = render))\n\n\
         $export\npreview #String = [settings._hidden.wrapper:[in item, State(3)]]\n"
    );
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "@provider settings, preview\n[:<p>[settings.caption]:[preview]</p>]\n",
            directory_entry,
        );
        let provider = fixture.root_source.with_file_name("provider");
        fs::create_dir(&provider).expect("create the exporting module");
        fs::write(provider.join("@mod.moth"), &source).expect("write the public surface");

        let built = fixture.build(&[]);
        let html = built
            .project
            .output_files
            .iter()
            .find_map(|output| match output.file_kind() {
                FileKind::Html(html) => Some(html),
                _ => None,
            })
            .expect("the entry must emit an HTML page");
        assert!(html.contains("<p>visible:ready</p>"), "{html}");
    }
}

fn assert_public_type_leak(marked_source: &str, token: &str, code: &str) {
    let (before, after) = marked_source
        .split_once('^')
        .expect("mark the leaking site");
    let source = format!("{STATE_DECLARATION}{before}{after}");
    let start = (STATE_DECLARATION.len() + before.len()) as u32;
    let end = start + token.len() as u32;
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new("@provider as published\n", directory_entry);
        let provider = fixture.root_source.with_file_name("provider");
        fs::create_dir(&provider).expect("create the exporting module");
        fs::write(provider.join("@mod.moth"), &source).expect("write one isolated public surface");

        let reports = expect_diagnosed(fixture.build_result(&[]));
        let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
        let (report, diagnostic) = errors.next().expect("expected a public type leak");
        assert_eq!(diagnostic.descriptor().code, code, "{source}");
        assert!(errors.next().is_none(), "unexpected cascades: {source}");

        let render = DiagnosticRenderContext::for_report(report);
        let primary = render
            .site_position(diagnostic.primary_site())
            .expect("retain the leaking site");
        assert!(
            primary
                .host_path
                .is_some_and(|path| path.ends_with("src/provider/@mod.moth")),
            "{source}"
        );
        assert_eq!(primary.byte_range, start..end, "{source}");
    }
}

fn assert_private_field_error(
    imports: &str,
    marked_source: &str,
    primary_token: &str,
    declaration_path: &str,
    field_name: &str,
    reason: &str,
) {
    // Mark the exact use without tying the assertion to the fixture's line layout.
    let (before, after) = marked_source
        .split_once('^')
        .expect("mark the primary token");
    let source = format!("{imports}{before}{after}");
    let start = (imports.len() + before.len()) as u32;
    let end = start + primary_token.len() as u32;
    for directory_entry in [true, false] {
        let entry_kind = if directory_entry {
            "directory"
        } else {
            "selected file"
        };
        let fixture = EntryFixture::new(&source, directory_entry);
        if declaration_path != "@entry.moth" {
            let provider = fixture.directory.path().join("src").join(declaration_path);
            fs::create_dir_all(provider.parent().unwrap()).expect("create field owner module");
            fs::write(provider, PROVIDER).expect("write field declarations");
            if imports.contains("@relay") {
                let relay = fixture.directory.path().join("src/relay");
                fs::write(
                    relay.join("@mod.moth"),
                    "@provider reading\n$export\nsnapshot #= reading\n",
                )
                .unwrap();
            }
        }
        let reports = expect_diagnosed(fixture.build_result(&[]));
        let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
        let (report, diagnostic) = errors.next().expect("expected private field diagnostic");
        assert_eq!(
            diagnostic.descriptor().code,
            "MOTH-RULE-0048",
            "{entry_kind}: {source}"
        );
        assert_eq!(
            diagnostic.reason_key(),
            Some(reason),
            "{entry_kind}: {source}"
        );
        assert!(
            errors.next().is_none(),
            "unexpected cascades in {entry_kind}: {source}"
        );

        let render = DiagnosticRenderContext::for_report(report);
        let primary = render
            .site_position(diagnostic.primary_site())
            .expect("retain use site");
        assert!(
            primary
                .host_path
                .is_some_and(|path| path.ends_with("src/@entry.moth")),
            "{entry_kind}: {source}"
        );
        assert_eq!(primary.byte_range, start..end, "{entry_kind}: {source}");

        let declaration = diagnostic
            .durable_labels()
            .filter_map(|label| render.site_position(label.site))
            .find(|site| {
                site.host_path
                    .is_some_and(|path| path.ends_with(declaration_path))
            })
            .expect("retain the original field declaration");
        if declaration_path == "@entry.moth" {
            let offset = imports.find(field_name).unwrap() as u32;
            assert_eq!(
                declaration.byte_range,
                offset..offset + field_name.len() as u32
            );
        }
        assert_eq!(declaration.start.line, declaration.end.line);
        let columns = declaration.start.column as usize..declaration.end.column as usize;
        assert_eq!(
            declaration.line.get(columns),
            Some(field_name),
            "{entry_kind}: {source}"
        );
    }
}
