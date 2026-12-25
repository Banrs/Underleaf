use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub(crate) blocks: BTreeMap<String, String>,
    pub(crate) environments: Vec<String>,
    pub(crate) bib_entry_types: Vec<String>,
    pub(crate) cite_commands: HashSet<String>,
    pub(crate) ref_commands: HashSet<String>,
    pub(crate) name_commands: HashSet<String>,
    pub(crate) math_environments: HashSet<String>,
    pub(crate) verbatim_environments: HashSet<String>,
    pub(crate) text_commands: HashSet<String>,
    pub(crate) preview_environments: HashSet<String>,
    pub packages: HashMap<String, String>,
    pub(crate) commands: Vec<(String, String)>,
    pub(crate) templates: Templates,
    pub(crate) symbol_groups: Vec<SymbolGroup>,
}

impl Catalog {
    pub(crate) fn symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.symbol_groups.iter().flat_map(|group| &group.symbols)
    }

    /// Whether a command's arguments are names, such as a label, a citation key or a file, rather than prose.
    pub(crate) fn takes_names(&self, command: &str) -> bool {
        [&self.name_commands, &self.cite_commands, &self.ref_commands]
            .iter()
            .any(|commands| commands.contains(command))
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub(crate) struct Templates {
    pub(crate) math: Vec<Template>,
    pub(crate) insert: Vec<Template>,
    pub(crate) list: Vec<Template>,
    pub(crate) references: Vec<Template>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub(crate) struct Template {
    pub(crate) title: String,
    pub(crate) body: String,
    #[serde(default)]
    pub(crate) inline: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub(crate) struct SymbolGroup {
    pub(crate) title: String,
    pub(crate) symbols: Vec<Symbol>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub(crate) struct Symbol {
    pub(crate) glyph: String,
    pub(crate) command: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Menus {
    templates: &'static Templates,
    symbol_groups: &'static [SymbolGroup],
}

pub(crate) fn menus() -> Menus {
    Menus {
        templates: &CATALOG.templates,
        symbol_groups: &CATALOG.symbol_groups,
    }
}

pub static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut catalog: Catalog =
        serde_json::from_str(include_str!("catalog.json")).expect("catalog.json is valid");
    let known = |command: &str| catalog.commands.iter().any(|(name, _)| name == command);
    let symbols = catalog.symbols().map(|symbol| &symbol.command);
    let more = symbols.filter(|command| !command.contains('{') && !known(command));
    let more: Vec<_> = more
        .map(|command| (command.clone(), command.clone()))
        .collect();
    catalog.commands.extend(more);
    catalog
});
