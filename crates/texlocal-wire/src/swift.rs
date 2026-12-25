use std::collections::BTreeSet;

use serde_json::Value;

use crate::ir::{Def, Field, Ir, PAYLOAD, Shape, Ty, case};

const PREAMBLE: &str = r#"import Foundation
import Observation

nonisolated protocol WireRequest: Encodable, Sendable {
    associatedtype Reply: Decodable & Sendable
    static var command: String { get }
}

nonisolated struct Done: Decodable, Hashable, Sendable {
    init() {}

    init(from decoder: any Decoder) throws {
        guard try decoder.singleValueContainer().decodeNil() else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not null"))
        }
    }
}
"#;

const DECODING: &str = "    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
";
const DECODED: &str = r#"        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
"#;
const ENCODING: &str = "    func encode(to encoder: any Encoder) throws {
        var wire = encoder.container(keyedBy: CodingKeys.self)
        switch self {
";

pub fn file(ir: &Ir) -> String {
    let mut out = PREAMBLE.to_owned();
    let mut seen = BTreeSet::new();
    let groups = ir.requests.iter().map(|r| r.group.as_str());
    for group in groups.filter(|group| seen.insert(*group)) {
        out += &format!("\nnonisolated protocol {group}Request: WireRequest {{}}\n");
    }
    let generic = ir.holding_payload();
    let mut swift = Swift { ir, generic, out };
    for (name, def) in &ir.defs {
        swift.out.push('\n');
        match &def.shape {
            Shape::Struct(fields) => swift.structure(name, def, fields),
            Shape::Units(units) => swift.enumeration(name, def, units),
            Shape::Union(cases) => swift.union(name, def, cases),
        }
    }
    for sections in &ir.stores {
        swift.store(sections);
    }
    swift.out
}

// Strings in Swift, as macOS asks the user before the test host reads ~/Documents.
pub fn said(said: &Value) -> String {
    let said: String = (said.as_array().expect("said is a list").iter())
        .map(|said| format!("    {},\n", raw(&said.to_string())))
        .collect();
    format!("nonisolated let wireSaid = [\n{said}]\n")
}

// A raw string opened with n #s ends at a quote followed by n #s and escapes at a backslash followed by n, so n is one
// more than the most #s after any quote or backslash in the text, as in the JSON string "#1" or TeX's \# (\\# in JSON).
fn raw(text: &str) -> String {
    let runs = text.split(['"', '\\']).skip(1);
    let most = runs.map(|after| after.len() - after.trim_start_matches('#').len());
    let hashes = "#".repeat(most.max().unwrap_or(0) + 1);
    format!("{hashes}\"{text}\"{hashes}")
}

fn ident(name: &str) -> String {
    const KEYWORDS: &str = "as associatedtype break case catch class continue default defer deinit do \
        else enum extension fallthrough false fileprivate for func guard if import in init inout \
        internal is let nil open operator private protocol public repeat return self static struct \
        subscript super switch throw throws true try typealias var where while";
    if KEYWORDS.split_whitespace().any(|keyword| keyword == name) {
        format!("`{name}`")
    } else {
        name.into()
    }
}

fn conformances(def: &Def) -> &'static str {
    match (def.decoded, def.encoded) {
        (true, true) => "Codable, Hashable, Sendable",
        (true, false) => "Decodable, Hashable, Sendable",
        _ => "Encodable, Hashable, Sendable",
    }
}

/// The Swift written so far.
struct Swift<'a> {
    ir: &'a Ir,
    generic: BTreeSet<&'a str>,
    out: String,
}

impl Swift<'_> {
    fn ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Bool => "Bool".into(),
            Ty::Int => "Int".into(),
            Ty::UInt64 => "UInt64".into(),
            Ty::Double => "Double".into(),
            Ty::String => "String".into(),
            Ty::Data => "Data".into(),
            Ty::Done => "Done".into(),
            Ty::List(ty) => format!("[{}]", self.ty(ty)),
            Ty::Map(ty) => format!("[String: {}]", self.ty(ty)),
            Ty::Optional(ty) => format!("{}?", self.ty(ty)),
            Ty::Named(name) if self.generic.contains(name.as_str()) => {
                format!("{name}<{PAYLOAD}>")
            }
            Ty::Named(name) => name.clone(),
        }
    }

    fn declared(&self, name: &str, def: &Def) -> String {
        if self.generic.contains(name) {
            format!("{name}<{PAYLOAD}: Decodable & Sendable>: Decodable, Sendable")
        } else {
            format!("{name}: {}", conformances(def))
        }
    }

    fn structure(&mut self, name: &str, def: &Def, fields: &[Field]) {
        if let Some(request) = self.ir.requests.iter().find(|r| r.name == name) {
            let (group, reply) = (&request.group, self.ty(&request.reply));
            self.out += &format!("nonisolated struct {name}: {group}Request {{\n");
            self.out += &format!("    typealias Reply = {reply}\n");
            self.out += &format!("    static let command = \"{name}\"\n");
            if !fields.is_empty() {
                self.out.push('\n');
            }
        } else {
            let declared = self.declared(name, def);
            self.out += &format!("nonisolated struct {declared} {{\n");
        }
        for field in fields {
            self.out += &format!("    var {}: {}\n", ident(&field.name), self.ty(&field.ty));
        }
        self.out += "}\n";
    }

    fn store(&mut self, sections: &str) {
        let Shape::Union(cases) = &self.ir.defs[sections].shape else {
            unreachable!("a store's sections are checked")
        };
        let name = sections.trim_end_matches("Section");
        self.out += &format!("\n@Observable\nfinal class {name}Store {{\n");
        for (case, ty) in cases {
            let ty = ty.as_ref().expect("a store's sections are checked");
            let rest = match ty {
                Ty::List(_) => " = []",
                Ty::Optional(_) => "",
                _ => "?",
            };
            let (case, ty) = (ident(case), self.ty(ty));
            self.out += &format!("    private(set) var {case}: {ty}{rest}\n");
        }
        self.out += &format!("\n    func apply(_ section: {sections}) {{\n");
        self.out += "        switch section {\n";
        for (case, _) in cases {
            self.out += &format!("        case .{case}(let value): self.{case} = value\n");
        }
        self.out += "        }\n    }\n}\n";
    }

    fn enumeration(&mut self, name: &str, def: &Def, units: &[(String, Option<String>)]) {
        let packed = self.ir.packed.iter().any(|kind| kind == name);
        let declared = if packed {
            "UInt32, CaseIterable, Hashable, Sendable".to_owned()
        } else {
            let codable = conformances(def).replace(", Hashable", ", CaseIterable, Hashable");
            format!("String, {codable}")
        };
        self.out += &format!("nonisolated enum {name}: {declared} {{\n");
        let cases: Vec<String> = (units.iter().enumerate())
            .map(|(place, (unit, _))| match case(unit, name) {
                case if packed => format!("{} = {place}", ident(&case)),
                case if case != *unit => format!("{} = \"{unit}\"", ident(&case)),
                case => ident(&case),
            })
            .collect();
        let valued = cases.iter().any(|case| case.contains(" = "));
        let between = if valued { "\n    case " } else { ", " };
        self.out += &format!("    case {}\n", cases.join(between));
        if units.iter().all(|(_, title)| title.is_some()) {
            self.out += "\n    var title: String {\n        switch self {\n";
            for (unit, title) in units {
                let title = title.as_deref().unwrap_or_default();
                self.out += &format!("        case .{unit}: \"{title}\"\n");
            }
            self.out += "        }\n    }\n";
        }
        self.out += "}\n";
    }

    fn union(&mut self, name: &str, def: &Def, cases: &[(String, Option<Ty>)]) {
        let declared = self.declared(name, def);
        self.out += &format!("nonisolated enum {declared} {{\n");
        for (case, value) in cases {
            let value = value.as_ref().map(|ty| format!("({})", self.ty(ty)));
            self.out += &format!("    case {}{}\n", ident(case), value.unwrap_or_default());
        }
        self.out += "\n    enum CodingKeys: String, CodingKey { case type, value }\n}\n";
        self.out += &format!("\nnonisolated extension {name} {{\n");
        if def.decoded {
            self.out += DECODING;
            for (case, value) in cases {
                let value = value
                    .as_ref()
                    .map(|ty| format!("(try wire.decode({}.self, forKey: .value))", self.ty(ty)));
                let value = value.unwrap_or_default();
                self.out += &format!("        case \"{case}\": self = .{case}{value}\n");
            }
            self.out += DECODED;
        }
        if def.encoded {
            if def.decoded {
                self.out.push('\n');
            }
            self.out += ENCODING;
            for (case, value) in cases {
                let encode = format!("try wire.encode(\"{case}\", forKey: .type)");
                self.out += &match value {
                    Some(_) => format!(
                        "        case .{case}(let value):\n            {encode}\n            try wire.encode(value, forKey: .value)\n"
                    ),
                    None => format!("        case .{case}: {encode}\n"),
                };
            }
            self.out += "        }\n    }\n";
        }
        self.out += "}\n";
    }
}
