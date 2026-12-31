// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The version rules of the interface between Hadal and an app (ADR-062, "Messages"). `interface/v1.proto`
//! records every field there has been in version 1. The messages may add to it, and nothing else.

mod schema;

use abyss_hadal_app::wire::VERSION;
use schema::{Schema, current};
use std::path::Path;

/// What the rules forbid in going from `before` to `now`.
fn broken(before: &(Schema, String), now: &Schema, version: &str) -> Vec<String> {
    let mut out = vec![];
    let (before, was) = before;
    for t in &before.types {
        let Some(new) = now.get(&t.name).filter(|n| n.is_enum == t.is_enum) else {
            out.push(format!("{} was removed", t.name));
            continue;
        };
        for f in &t.fields {
            let place = format!("{} number {}", t.name, f.number);
            match new.fields.iter().find(|n| n.number == f.number) {
                None => out.push(format!("{place} (`{}`) was removed", f.name)),
                Some(n) if (&n.name, &n.kind, &n.oneof) != (&f.name, &f.kind, &f.oneof) => {
                    out.push(format!("{place} was `{} {}` and is `{} {}`", f.kind, f.name, n.kind, n.name));
                }
                Some(_) => {}
            }
        }
    }
    let count = |s: &Schema| s.types.iter().map(|t| 1 + t.fields.len()).sum::<usize>();
    let number = |v: &str| v.split('.').map(|n| n.parse::<u32>().unwrap()).collect::<Vec<_>>();
    if number(version) < number(was) {
        out.push(format!("the version went down from {was}"));
    }
    if out.is_empty() && count(now) > count(before) && number(version) <= number(was) {
        out.push(format!("something was added, so the version has to be higher than {was}"));
    }
    out
}

#[test]
fn the_messages_keep_to_the_version_rules() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("interface/v{}.proto", VERSION.major));
    let (now, version) = (current(), VERSION.to_string());
    let update = std::env::var_os("HADAL_UPDATE_INTERFACE").is_some();
    // Git may have changed the line ends.
    let recorded = std::fs::read_to_string(&path).map(|s| s.replace("\r\n", "\n"));
    if let Ok(recorded) = &recorded {
        let broken = broken(&Schema::from_proto(recorded), &now, &version);
        assert!(broken.is_empty(), "apps that are out there would break (docs/design-app-interface.md):\n{}", broken.join("\n"));
    }
    if update {
        std::fs::write(&path, now.to_proto(&version)).unwrap();
        return;
    }
    let recorded = recorded.expect("the record of the messages");
    assert!(
        recorded == now.to_proto(&version),
        "{} is out of date. Run `HADAL_UPDATE_INTERFACE=1 cargo test -p abyss-hadal-app --test interface`",
        path.display()
    );
}

/// Two sides have to understand each other this far, or neither can say that the versions do not fit. Compared
/// with version 1 for good, also when there is a version 2.
#[test]
fn the_hello_is_the_same_in_every_major_version() {
    let (mut first, _) = Schema::from_proto(&include_str!("../interface/v1.proto").replace("\r\n", "\n"));
    first.types.retain(|t| ["ToApp", "ToHadal", "Hello", "Welcome", "Refused", "Pool", "Slots", "Slot"].contains(&&*t.name));
    let kept = ["id", "slots", "hello", "welcome", "refused"];
    first.types.iter_mut().filter(|t| t.name.starts_with("To")).for_each(|t| t.fields.retain(|f| kept.contains(&&*f.name)));
    assert_eq!(first.types.iter().map(|t| t.fields.len()).sum::<usize>(), 4 + 3 + 4 + 5 + 1 + 3 + 1 + 2);
    assert_eq!(broken(&(first, "1.0".into()), &current(), &u32::MAX.to_string()), Vec::<String>::new());
}

#[test]
fn the_record_reads_back() {
    let (mut now, version) = (current(), VERSION.to_string());
    let read = Schema::from_proto(&now.to_proto(&version));
    for t in &mut now.types {
        t.doc.clear();
        t.fields.iter_mut().for_each(|f| f.doc.clear());
    }
    assert_eq!(read, (now, version));
}

#[test]
fn a_forbidden_change_is_found_and_an_addition_is_not() {
    let source = |fields: &str| Schema::read(&format!("#[derive(Clone, prost::Message)] pub struct M {{ {fields} }}"));
    let a = r#"#[prost(string, tag = "1")] pub a: String,"#;
    let b = r#"#[prost(uint32, tag = "2")] pub b: u32,"#;
    let before = (source(&format!("{a}{b}")), "1.3".to_string());
    let check = |fields: &str, version: &str| broken(&before, &source(fields), version).join("; ");
    assert_eq!(check(&format!("{a}{b}"), "1.3"), "");

    let c = r#"#[prost(message, optional, tag = "3")] pub c: Option<M>,"#;
    assert_eq!(check(&format!("{a}{b}{c}"), "1.4"), "");
    assert!(check(&format!("{a}{b}{c}"), "1.3").contains("higher than 1.3"));

    let changed = [
        ("removed", a.to_string()),
        ("reused", format!("{a}{}", b.replace("pub b", "pub other"))),
        ("another type", format!("{a}{}", b.replace("uint32", "uint64"))),
        ("another number", format!("{a}{}", b.replace("\"2\"", "\"4\""))),
        ("optional now", format!("{a}{}", b.replace("uint32,", "uint32, optional,"))),
    ];
    for (what, fields) in changed {
        assert!(check(&fields, "1.4").contains("M number 2"), "{what}: {}", check(&fields, "1.4"));
    }
    assert!(check(&format!("{a}{b}"), "1.2").contains("went down from 1.3"));
    let gone = broken(&before, &Schema::default(), "1.4");
    assert_eq!(gone, ["M was removed"]);

    let values = |v: &str| Schema::read(&format!("#[derive(prost::Enumeration)] pub enum E {{ {v} }}"));
    let before = (values("A = 0, B = 1"), "1.0".to_string());
    assert_eq!(broken(&before, &values("A = 0, B = 1, C = 2"), "1.1"), Vec::<String>::new());
    assert_eq!(broken(&before, &values("A = 0, C = 1"), "1.1"), ["E number 1 was ` E_B` and is ` E_C`"]);
}
