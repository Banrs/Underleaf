use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

pub const PAYLOAD: &str = "Payload";

#[derive(Debug, PartialEq)]
pub enum Ty {
    Bool,
    Int,
    UInt64,
    Double,
    String,
    Data,
    Done,
    List(Box<Self>),
    Map(Box<Self>),
    Optional(Box<Self>),
    Named(String),
}

#[derive(Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, PartialEq)]
pub enum Shape {
    Struct(Vec<Field>),
    Units(Vec<(String, Option<String>)>),
    Union(Vec<(String, Option<Ty>)>),
}

pub struct Def {
    pub shape: Shape,
    pub decoded: bool,
    pub encoded: bool,
}

pub struct Request {
    pub name: String,
    pub group: String,
    pub reply: Ty,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Way {
    In,
    Out,
}

#[derive(Default)]
pub struct Ir {
    pub defs: BTreeMap<String, Def>,
    pub requests: Vec<Request>,
    pub stores: Vec<String>,
    pub packed: Vec<String>,
}

impl Ir {
    pub fn add(&mut self, defs: &Map<String, Value>, way: Way) {
        for (name, schema) in defs {
            type_name(name, defs);
            if name == PAYLOAD {
                assert!(*schema == Value::Bool(true), "{PAYLOAD} is a type's name");
                continue;
            }
            let shape = shape(name, schema, way);
            let def = self
                .defs
                .entry(name.clone())
                .and_modify(|def| {
                    assert!(
                        def.shape == shape,
                        "{name} differs between what Swift sends and what it reads"
                    );
                })
                .or_insert(Def {
                    shape,
                    decoded: false,
                    encoded: false,
                });
            match way {
                Way::In => def.encoded = true,
                Way::Out => def.decoded = true,
            }
        }
    }

    pub fn request(&mut self, name: &str, group: &str, request: &Value, reply: &Value) {
        let named = ty(request);
        assert!(
            named == Ty::Named(name.into()),
            "the request {name} isn't a struct"
        );
        assert!(
            !self.defs.contains_key(&format!("{group}Request")),
            "{group}Request is a type's name"
        );
        self.requests.push(Request {
            name: name.into(),
            group: group.into(),
            reply: ty(reply),
        });
    }

    pub fn store(&mut self, sections: &Value) {
        let Ty::Named(name) = ty(sections) else {
            panic!("a store's sections aren't a named enum")
        };
        assert!(name.ends_with("Section"), "{name} doesn't end in Section");
        self.stores.push(name);
    }

    pub fn pack(&mut self, kinds: &Value) {
        let Ty::Named(name) = ty(kinds) else {
            panic!("a packed kind isn't a named enum")
        };
        let units = matches!(self.defs[&name].shape, Shape::Units(_));
        assert!(units, "{name} isn't an enum of names");
        self.packed.push(name);
    }

    pub fn check(&self) {
        for store in &self.stores {
            let Shape::Union(cases) = &self.defs[store].shape else {
                panic!("{store} isn't a tagged union")
            };
            assert!(
                cases.iter().all(|(_, value)| value.is_some()),
                "{store} has a case without a value"
            );
        }
        let held = self.defs.values().flat_map(Def::holds);
        for ty in held.chain(self.requests.iter().map(|r| &r.reply)) {
            if let Some(name) = ty.named() {
                let defined = name == PAYLOAD || self.defs.contains_key(name);
                assert!(defined, "{name} has no definition");
            }
        }
    }

    pub fn holding_payload(&self) -> BTreeSet<&str> {
        let mut holding = BTreeSet::from([PAYLOAD]);
        while let Some(name) = self.defs.keys().find(|name| {
            let held = |ty: &&Ty| ty.named().is_some_and(|n| holding.contains(n));
            !holding.contains(name.as_str()) && self.defs[*name].holds().iter().any(held)
        }) {
            holding.insert(name);
        }
        holding.remove(PAYLOAD);
        holding
    }
}

impl Def {
    fn holds(&self) -> Vec<&Ty> {
        match &self.shape {
            Shape::Struct(fields) => fields.iter().map(|f| &f.ty).collect(),
            Shape::Union(cases) => cases.iter().filter_map(|(_, ty)| ty.as_ref()).collect(),
            Shape::Units(_) => Vec::new(),
        }
    }
}

impl Ty {
    fn named(&self) -> Option<&str> {
        match self {
            Self::List(ty) | Self::Map(ty) | Self::Optional(ty) => ty.named(),
            Self::Named(name) => Some(name),
            _ => None,
        }
    }
}

/// Whether a name is letters and digits, the first of them as `first` asks.
fn plain(name: &str, first: fn(&char) -> bool) -> bool {
    name.starts_with(|c| first(&c)) && name.chars().all(|c| c.is_ascii_alphanumeric())
}

fn type_name(name: &str, defs: &Map<String, Value>) {
    let plain = plain(name, char::is_ascii_uppercase);
    assert!(plain, "{name} isn't a plain type name");
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let alone = base == name || !defs.contains_key(base);
    assert!(alone, "two types are named {base}");
}

fn member_name(name: &str, of: &str) -> String {
    let plain = plain(name, char::is_ascii_lowercase);
    assert!(plain, "{of}.{name} isn't camelCase");
    name.into()
}

pub fn case(unit: &str, of: &str) -> String {
    let mut words = unit.split('_');
    let first = words.next().unwrap_or_default().to_owned();
    let rest = words.map(|word| word[..1].to_uppercase() + &word[1..]);
    member_name(&(first + &rest.collect::<String>()), of)
}

/// Checks that a schema has only what is read here, so that nothing is passed over.
fn checked(schema: &Value) {
    let Value::Object(fields) = schema else {
        panic!("an untyped value: {schema}")
    };
    const KNOWN: &str = "$ref additionalProperties anyOf const contentEncoding default enum format items maximum \
        minimum oneOf properties required title type uniqueItems";
    let known = |key: &&String| KNOWN.split_whitespace().any(|known| known == *key);
    if let Some(key) = fields.keys().find(|key| !known(key)) {
        panic!("a shape Swift isn't written for ({key}): {schema}")
    }
}

fn ty(schema: &Value) -> Ty {
    checked(schema);
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.strip_prefix("#/$defs/");
        return Ty::Named(name.expect("a local reference").into());
    }
    match schema["anyOf"].as_array().map(Vec::as_slice) {
        Some([some, none]) if *none == json!({ "type": "null" }) => return optional(ty(some)),
        Some(options) => panic!("an untagged union: {options:?}"),
        None => {}
    }
    let kind = match &schema["type"] {
        Value::Array(kinds) => match kinds.as_slice() {
            [kind, null] if null == "null" => {
                let mut one = schema.clone();
                one["type"] = kind.clone();
                return optional(ty(&one));
            }
            _ => panic!("a value of several types: {kinds:?}"),
        },
        Value::String(kind) => kind.as_str(),
        _ => panic!("a value of no type: {schema}"),
    };
    let named = ["enum", "const", "oneOf"]
        .iter()
        .all(|key| schema[key].is_null());
    assert!(named, "an enum that isn't named");
    match kind {
        "boolean" => Ty::Bool,
        "integer" if schema["format"] == "uint64" => Ty::UInt64,
        "integer" => Ty::Int,
        "number" => Ty::Double,
        "string" => match &schema["contentEncoding"] {
            Value::Null => Ty::String,
            base64 if base64 == "base64" => Ty::Data,
            other => panic!("a string encoded as {other}"),
        },
        "null" => Ty::Done,
        "array" => Ty::List(Box::new(ty(&schema["items"]))),
        "object" if schema["properties"].is_null() => match &schema["additionalProperties"] {
            Value::Bool(_) | Value::Null => panic!("a map of untyped values"),
            values => Ty::Map(Box::new(ty(values))),
        },
        _ => panic!("a nested struct that isn't named: {schema}"),
    }
}

fn optional(ty: Ty) -> Ty {
    let once = !matches!(ty, Ty::Optional(_) | Ty::Done);
    assert!(once, "an optional that is optional again");
    Ty::Optional(Box::new(ty))
}

fn shape(name: &str, schema: &Value, way: Way) -> Shape {
    checked(schema);
    if let Some(options) = schema["oneOf"].as_array() {
        return choices(name, options);
    }
    assert!(schema["anyOf"].is_null(), "{name} is an untagged union");
    match schema["type"].as_str() {
        Some("string") => {
            let Some(units) = schema["enum"].as_array() else {
                panic!("{name} is a string, not a struct or an enum")
            };
            let units: Vec<_> = units.iter().map(|unit| unit.as_str().unwrap()).collect();
            let cases: BTreeSet<_> = units.iter().map(|unit| case(unit, name)).collect();
            assert!(cases.len() == units.len(), "{name} has a case twice");
            Shape::Units(units.into_iter().map(|unit| (unit.into(), None)).collect())
        }
        Some("object") => fields(name, schema, way),
        _ => panic!("{name} is neither a struct nor an enum"),
    }
}

fn fields(name: &str, schema: &Value, way: Way) -> Shape {
    match schema["additionalProperties"] {
        Value::Bool(false) => {}
        Value::Null => assert!(
            way == Way::Out,
            "{name} is read by the core without deny_unknown_fields"
        ),
        _ => panic!("{name} keeps unknown fields"),
    }
    let properties = schema["properties"].as_object().into_iter().flatten();
    let required = schema["required"].as_array();
    let fields = properties.map(|(field, schema)| {
        assert!(field != "type", "{name} has a field named type");
        let required = required.is_some_and(|required| required.iter().any(|r| r == field));
        let (field, ty) = (member_name(field, name), ty(schema));
        assert!(ty != Ty::Done, "{name}.{field} is always null");
        assert!(
            required || matches!(ty, Ty::Optional(_)),
            "{name}.{field} can be left out but isn't optional"
        );
        Field { name: field, ty }
    });
    Shape::Struct(fields.collect())
}

fn choices(name: &str, options: &[Value]) -> Shape {
    options.iter().for_each(checked);
    let unit = |option: &Value| {
        let unit = option["const"]
            .as_str()
            .filter(|_| option["type"] == "string")?;
        let title = option["title"].as_str().map(str::to_owned);
        assert!(title.is_some(), "{name} titles only some cases");
        Some((member_name(unit, name), title))
    };
    if let Some(units) = options.iter().map(unit).collect::<Option<Vec<_>>>() {
        return Shape::Units(units);
    }
    let case = |option: &Value| {
        let Some(properties) = option["properties"].as_object() else {
            panic!("{name} isn't a tagged union")
        };
        let tag = properties.get("type").and_then(|tag| tag["const"].as_str());
        let tag = tag.unwrap_or_else(|| panic!("{name} isn't tagged by type"));
        let value = properties.get("value").map(ty);
        let keys = properties.len() == 1 + usize::from(value.is_some());
        let required = option["required"].as_array().map_or(0, Vec::len) == properties.len();
        assert!(
            keys && required,
            "{name} isn't adjacently tagged as type and value"
        );
        (member_name(tag, name), value)
    };
    Shape::Union(options.iter().map(case).collect())
}
