// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The interface's messages as data, read from the source of their Rust types, and as a `.proto` file.
#![allow(dead_code)] // Each test uses a part.

use std::collections::BTreeMap;
use std::fmt::Write;
use syn::{Attribute, Item, LitStr};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    /// In the order of the source.
    pub types: Vec<Type>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    pub name: String,
    pub is_enum: bool,
    pub doc: Vec<String>,
    pub fields: Vec<Field>,
}

/// A field of a message or a value of an enum.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub number: u32,
    pub name: String,
    /// As protobuf writes it, with `optional` or `repeated`. Empty for an enum's value.
    pub kind: String,
    pub oneof: Option<String>,
    pub doc: Vec<String>,
}

pub fn current() -> Schema {
    Schema::read(include_str!("../../src/wire/messages.rs"))
}

impl Schema {
    pub fn read(source: &str) -> Schema {
        let file = syn::parse_file(source).expect("messages.rs is Rust");
        let derives = |attrs: &[Attribute], what: &str| {
            attrs.iter().any(|a| a.path().is_ident("derive") && quoted(a).split([' ', ',', ':', '(', ')']).any(|w| w == what))
        };
        let mut oneofs = BTreeMap::new();
        for item in &file.items {
            if let Item::Enum(e) = item
                && derives(&e.attrs, "Oneof")
            {
                let fields = e.variants.iter().map(|v| {
                    let syn::Fields::Unnamed(f) = &v.fields else { panic!("{}: a oneof's variant holds one type", v.ident) };
                    field(&v.attrs, snake(&v.ident.to_string()), &f.unnamed[0].ty)
                });
                oneofs.insert(e.ident.to_string(), fields.collect::<Vec<_>>());
            }
        }
        let mut types = vec![];
        for item in &file.items {
            match item {
                Item::Struct(s) => {
                    assert!(derives(&s.attrs, "Message"), "{} is no message", s.ident);
                    let mut fields = vec![];
                    for f in &s.fields {
                        let name = f.ident.as_ref().expect("a named field").to_string().trim_start_matches("r#").to_string();
                        let prost = prost(&f.attrs);
                        let Some(of) = prost.get("oneof") else {
                            fields.push(field(&f.attrs, name, &f.ty));
                            continue;
                        };
                        let inside = &oneofs[of];
                        let numbers: Vec<_> = inside.iter().map(|f| f.number.to_string()).collect();
                        assert_eq!(numbers.join(", "), prost["tags"], "the tags of {}.{name}", s.ident);
                        fields.extend(inside.iter().cloned().map(|f| Field { oneof: Some(name.clone()), ..f }));
                    }
                    types.push(Type { name: s.ident.to_string(), is_enum: false, doc: doc(&s.attrs), fields });
                }
                Item::Enum(e) if derives(&e.attrs, "Enumeration") => {
                    let value = |v: &syn::Variant| {
                        let number = &v.discriminant.as_ref().expect("a number").1;
                        let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Int(number), .. }) = number else {
                            panic!("{} is no number", v.ident)
                        };
                        let name = format!("{}_{}", snake(&e.ident.to_string()), snake(&v.ident.to_string())).to_uppercase();
                        Field { number: number.base10_parse().unwrap(), name, kind: String::new(), oneof: None, doc: doc(&v.attrs) }
                    };
                    types.push(Type {
                        name: e.ident.to_string(),
                        is_enum: true,
                        doc: doc(&e.attrs),
                        fields: e.variants.iter().map(value).collect(),
                    });
                }
                Item::Enum(_) | Item::Use(_) => {}
                _ => panic!("messages.rs holds messages only"),
            }
        }
        for t in &types {
            for (i, f) in t.fields.iter().enumerate() {
                assert!(t.fields[..i].iter().all(|o| o.number != f.number && o.name != f.name), "{}.{} is there twice", t.name, f.name);
            }
        }
        Schema { types }
    }

    pub fn get(&self, name: &str) -> Option<&Type> {
        self.types.iter().find(|t| t.name == name)
    }

    pub fn to_proto(&self, version: &str) -> String {
        let mut out = format!(
            "// SPDX-FileCopyrightText: 2026 Abyssinian Systems\n// SPDX-License-Identifier: GPL-3.0-or-later\n\n\
             // The interface between Hadal and an app (hadal ADR-062), {VERSION}{version}.\n//\n\
             // Written from crates/abyss-hadal-app/src/wire/messages.rs in AbyssinianSystems/hadal, by\n\
             // `HADAL_UPDATE_INTERFACE=1 cargo test -p abyss-hadal-app --test interface`. It records every field\n\
             // there has been: do not edit it. docs/design-app-interface.md there says how it is used.\n\n\
             syntax = \"proto3\";\n\npackage hadal.app.v{};\n",
            version.split('.').next().unwrap()
        );
        for t in &self.types {
            out.push('\n');
            comment(&mut out, "", &t.doc);
            writeln!(out, "{} {} {{", if t.is_enum { "enum" } else { "message" }, t.name).unwrap();
            let mut oneof: Option<&str> = None;
            for f in &t.fields {
                if oneof != f.oneof.as_deref() {
                    if oneof.is_some() {
                        out.push_str("  }\n");
                    }
                    oneof = f.oneof.as_deref();
                    if let Some(name) = oneof {
                        writeln!(out, "  oneof {name} {{").unwrap();
                    }
                }
                let indent = if oneof.is_some() { "    " } else { "  " };
                comment(&mut out, indent, &f.doc);
                let space = if f.kind.is_empty() { "" } else { " " };
                writeln!(out, "{indent}{}{space}{} = {};", f.kind, f.name, f.number).unwrap();
            }
            if oneof.is_some() {
                out.push_str("  }\n");
            }
            out.push_str("}\n");
        }
        out
    }

    /// Reads what [`Schema::to_proto`] wrote, without the comments, and its version.
    pub fn from_proto(text: &str) -> (Schema, String) {
        let version = text.lines().find_map(|l| Some(l.split_once(VERSION)?.1.trim_end_matches('.').to_string())).expect("a version");
        let mut types: Vec<Type> = vec![];
        let mut oneof = None;
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")) {
            let words: Vec<&str> = line.trim_end_matches(';').split(' ').collect();
            match words[..] {
                ["syntax" | "package", ..] => {}
                [what @ ("message" | "enum"), name, "{"] => {
                    oneof = None;
                    types.push(Type { name: name.into(), is_enum: what == "enum", doc: vec![], fields: vec![] });
                }
                ["oneof", name, "{"] => oneof = Some(name.to_string()),
                ["}"] => oneof = None,
                [ref kind @ .., name, "=", number] => {
                    let number = number.parse().unwrap_or_else(|_| panic!("`{line}`"));
                    let field = Field { number, name: name.into(), kind: kind.join(" "), oneof: oneof.clone(), doc: vec![] };
                    types.last_mut().expect("inside a type").fields.push(field);
                }
                _ => panic!("cannot read `{line}`"),
            }
        }
        (Schema { types }, version)
    }
}

const VERSION: &str = "version ";

fn comment(out: &mut String, indent: &str, doc: &[String]) {
    for line in doc {
        writeln!(out, "{indent}//{line}").unwrap();
    }
}

/// An attribute as text.
fn quoted(a: &Attribute) -> String {
    match &a.meta {
        syn::Meta::List(l) => l.tokens.to_string(),
        _ => String::new(),
    }
}

fn doc(attrs: &[Attribute]) -> Vec<String> {
    let line = |a: &Attribute| match &a.meta {
        syn::Meta::NameValue(syn::MetaNameValue { path, value: syn::Expr::Lit(l), .. }) if path.is_ident("doc") => match &l.lit {
            syn::Lit::Str(s) => Some(s.value()),
            _ => None,
        },
        _ => None,
    };
    attrs.iter().filter_map(line).collect()
}

/// `#[prost(string, optional, tag = "2")]` as `string`, `optional` and `tag` with `2`.
fn prost(attrs: &[Attribute]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for a in attrs.iter().filter(|a| a.path().is_ident("prost")) {
        a.parse_nested_meta(|m| {
            let value = if m.input.peek(syn::Token![=]) { m.value()?.parse::<LitStr>()?.value() } else { String::new() };
            out.insert(m.path.get_ident().expect("one word").to_string(), value);
            Ok(())
        })
        .expect("a prost attribute");
    }
    out
}

fn field(attrs: &[Attribute], name: String, ty: &syn::Type) -> Field {
    let mut prost = prost(attrs);
    let number = prost.remove("tag").unwrap_or_else(|| panic!("{name} has no tag")).parse().unwrap();
    let optional = prost.remove("optional").is_some();
    let repeated = prost.remove("repeated").is_some();
    let (what, value) = prost.pop_first().unwrap_or_else(|| panic!("{name} has no type"));
    assert!(prost.is_empty(), "{name}: {prost:?}");
    let kind = match what.as_str() {
        "message" => inner(ty),
        "enumeration" => value,
        "btree_map" => {
            let (key, v) = value.split_once(", ").expect("a key and a value");
            format!("map<{key}, {}>", if v == "message" { inner(ty) } else { v.into() })
        }
        _ => what.clone(),
    };
    // Every message can be absent, so protobuf does not say it.
    let label = match (repeated, optional && what != "message") {
        (true, _) => "repeated ",
        (_, true) => "optional ",
        _ => "",
    };
    Field { number, name, kind: format!("{label}{kind}"), oneof: None, doc: doc(attrs) }
}

/// The last type in `Option<..>`, `Vec<..>` or `BTreeMap<.., ..>`.
fn inner(ty: &syn::Type) -> String {
    let syn::Type::Path(p) = ty else { panic!("a field's type is a path") };
    let last = p.path.segments.last().unwrap();
    if let syn::PathArguments::AngleBracketed(a) = &last.arguments
        && let Some(syn::GenericArgument::Type(t)) = a.args.last()
    {
        return inner(t);
    }
    last.ident.to_string()
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}
